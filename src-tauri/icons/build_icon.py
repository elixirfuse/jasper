from PIL import Image, ImageDraw

SIZE = 1024
TOP = (181, 80, 46)    # #B5502E
BOT = (122, 46, 26)    # #7A2E1A

# vertical gradient
grad = Image.new("RGB", (SIZE, SIZE))
px = grad.load()
for y in range(SIZE):
    t = y / (SIZE - 1)
    r = round(TOP[0] + (BOT[0]-TOP[0])*t)
    g = round(TOP[1] + (BOT[1]-TOP[1])*t)
    b = round(TOP[2] + (BOT[2]-TOP[2])*t)
    for x in range(SIZE):
        px[x, y] = (r, g, b)

# squircle mask (macOS icon grid proportions, slightly enlarged to avoid a
# gray ring under Tahoe's own mask). margin 40 -> body 944, radius ~0.225*body.
margin = 40
radius = 212
mask = Image.new("L", (SIZE, SIZE), 0)
md = ImageDraw.Draw(mask)
md.rounded_rectangle([margin, margin, SIZE-margin, SIZE-margin], radius=radius, fill=255)

tile = Image.new("RGBA", (SIZE, SIZE), (0,0,0,0))
tile.paste(grad, (0,0), mask)

# octagon at 82%, centered
oct_src = Image.open("/tmp/icns_check/icon.iconset/icon_512x512@2x.png").convert("RGBA")
target = round(SIZE * 0.82)  # 840
oct_r = oct_src.resize((target, target), Image.LANCZOS)
off = (SIZE - target) // 2
tile.alpha_composite(oct_r, (off, off))

tile.save("/tmp/jasper_icon_1024.png")
print("wrote /tmp/jasper_icon_1024.png", tile.size)
