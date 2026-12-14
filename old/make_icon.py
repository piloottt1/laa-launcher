from PIL import Image, ImageDraw, ImageOps

source = Image.open('src/assets/laa-logo.png').convert('RGB')
size = 1024

icon = Image.new('RGBA', (size, size), (0, 0, 0, 0))
pixels = icon.load()
for y in range(size):
    t = y / (size - 1)
    green = int(93 + 94 * t)
    for x in range(size):
        pixels[x, y] = (0, green, 13, 255)

text_mask = ImageOps.grayscale(source).point(lambda p: max(0, min(255, (p - 130) * 2)))
box = text_mask.getbbox()
if not box:
    raise RuntimeError('Текст LAA не найден в исходном логотипе')
text_mask = text_mask.crop(box)
text_mask = text_mask.resize((790, 300), Image.Resampling.LANCZOS)
icon.paste((255, 255, 255, 255), ((size - 790) // 2, (size - 300) // 2), text_mask)

alpha = Image.new('L', (size, size), 0)
draw = ImageDraw.Draw(alpha)
draw.rounded_rectangle((8, 8, size - 9, size - 9), radius=210, fill=255)
icon.putalpha(Image.composite(icon.getchannel('A'), Image.new('L', (size, size), 0), alpha))
icon.save('icon.ico', sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)])
icon.resize((256, 256), Image.Resampling.LANCZOS).save('icon-preview.png')
