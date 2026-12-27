use anyhow::{bail, Result};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

const RETRIES: usize = 8;

// Reuse connections across the manifest, catalog, profiles and translations.
pub(crate) fn get(url: &str) -> ureq::Request {
    static HTTP: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    HTTP.get_or_init(ureq::Agent::new).get(url)
}

/// Keep a partial download between attempts and verify the complete artifact before publishing it.
pub fn fetch_verified(
    url: &str,
    target: &Path,
    expected_size: Option<u64>,
    sha256: &str,
    max_size: u64,
    progress: impl Fn(u64, Option<u64>),
) -> Result<()> {
    let local_test_url = cfg!(test) && url.starts_with("http://127.0.0.1:");
    if (!url.starts_with("https://") && !local_test_url)
        || sha256.len() != 64
        || !sha256.bytes().all(|b| b.is_ascii_hexdigit())
    {
        bail!("invalidDownload");
    }
    if target.exists() && crate::core::sha256_file(target)?.eq_ignore_ascii_case(sha256) {
        return Ok(());
    }
    if target.exists() {
        fs::remove_file(target)?;
    }
    fs::create_dir_all(
        target
            .parent()
            .ok_or_else(|| anyhow::anyhow!("invalidPath"))?,
    )?;
    let partial = target.with_extension("part");
    let mut last_error = String::new();
    for attempt in 0..RETRIES {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis((attempt as u64).min(5) * 900));
        }
        let mut offset = fs::metadata(&partial).map(|m| m.len()).unwrap_or(0);
        if offset > max_size || expected_size.is_some_and(|size| offset > size) {
            File::create(&partial)?;
            offset = 0;
        }
        if expected_size == Some(offset) && offset > 0 {
            if crate::core::sha256_file(&partial)?.eq_ignore_ascii_case(sha256) {
                fs::rename(&partial, target)?;
                progress(offset, expected_size);
                return Ok(());
            }
            File::create(&partial)?;
            offset = 0;
        }
        let mut request = get(url)
            .set("Accept-Encoding", "identity")
            .timeout(Duration::from_secs(90));
        if offset > 0 {
            request = request.set("Range", &format!("bytes={offset}-"));
        }
        let response = match request.call() {
            Ok(response) => response,
            Err(error) => {
                last_error = error.to_string();
                continue;
            }
        };
        if !response.get_url().starts_with("https://")
            && !(cfg!(test) && response.get_url().starts_with("http://127.0.0.1:"))
        {
            bail!("insecureDownloadRedirect");
        }
        if offset > 0 && response.status() == 200 {
            File::create(&partial)?;
            offset = 0;
        } else if offset > 0 && response.status() == 206 {
            let expected_range = format!("bytes {offset}-");
            if !response
                .header("Content-Range")
                .is_some_and(|h| h.starts_with(&expected_range))
            {
                File::create(&partial)?;
                last_error = "invalid range response".into();
                continue;
            }
        } else if offset == 0 && response.status() != 200 {
            last_error = format!("HTTP {}", response.status());
            continue;
        }
        let size = expected_size.or_else(|| {
            response
                .header("Content-Length")
                .and_then(|value| value.parse::<u64>().ok())
                .map(|length| length + offset)
        });
        let mut input = response.into_reader();
        let mut output = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&partial)?;
        let mut buffer = vec![0u8; 1024 * 1024];
        let mut received = offset;
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        let mut last_update = std::time::Instant::now();
        let mut interrupted = false;
        loop {
            let n = match input.read(&mut buffer) {
                Ok(n) => n,
                Err(error) => {
                    last_error = error.to_string();
                    interrupted = true;
                    break;
                }
            };
            if n == 0 {
                break;
            }
            output.write_all(&buffer[..n])?;
            if offset == 0 {
                hash.update(&buffer[..n]);
            }
            received += n as u64;
            if received > max_size || size.is_some_and(|limit| received > limit) {
                bail!("archiveTooLarge");
            }
            if last_update.elapsed() >= Duration::from_millis(100) {
                progress(received, size);
                last_update = std::time::Instant::now();
            }
        }
        output.flush()?;
        drop(output);
        progress(received, size);
        if interrupted {
            continue;
        }
        if size.is_some_and(|size| received != size) {
            last_error = "incomplete response".into();
            continue;
        }
        // Resumed transfers also need to verify the bytes from earlier attempts.
        let digest = if offset == 0 {
            format!("{:x}", hash.finalize())
        } else {
            crate::core::sha256_file(&partial)?
        };
        if !digest.eq_ignore_ascii_case(sha256) {
            File::create(&partial)?;
            last_error = "SHA-256 mismatch".into();
            continue;
        }
        fs::rename(&partial, target)?;
        return Ok(());
    }
    bail!("downloadFailed|detail={last_error}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[test]
    fn resumes_interrupted_download() {
        let payload = vec![0x5au8; 32 * 1024];
        let checksum = format!("{:x}", Sha256::digest(&payload));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server_payload = payload.clone();
        let server = std::thread::spawn(move || {
            for attempt in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut request = [0u8; 4096];
                let count = stream.read(&mut request).unwrap();
                let request = String::from_utf8_lossy(&request[..count]);
                if attempt == 0 {
                    assert!(!request.contains("Range:"));
                    write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        server_payload.len()
                    )
                    .unwrap();
                    stream.write_all(&server_payload[..8192]).unwrap();
                } else {
                    assert!(request.contains("Range: bytes=8192-"));
                    write!(stream, "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes 8192-{}/{}\r\nConnection: close\r\n\r\n", server_payload.len() - 8192, server_payload.len() - 1, server_payload.len()).unwrap();
                    stream.write_all(&server_payload[8192..]).unwrap();
                }
            }
        });
        let folder = tempfile::tempdir().unwrap();
        let target = folder.path().join("test.zip");
        fetch_verified(
            &format!("http://{address}/test"),
            &target,
            Some(payload.len() as u64),
            &checksum,
            1024 * 1024,
            |_, _| {},
        )
        .unwrap();
        server.join().unwrap();
        assert_eq!(fs::read(&target).unwrap(), payload);
        assert!(!target.with_extension("part").exists());
    }
}
