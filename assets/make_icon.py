"""Draws the app icon: a chip on a rounded square. Writes icon.png, icon.ico and icon.icns."""
import pathlib, shutil, subprocess, tempfile
from PIL import Image, ImageDraw

here = pathlib.Path(__file__).parent
S = 1024
img = Image.new("RGBA", (S, S), (0, 0, 0, 0))
d = ImageDraw.Draw(img)
accent, dark, white = (18, 165, 148, 255), (17, 17, 17, 255), (255, 255, 255, 255)
d.rounded_rectangle((64, 64, 960, 960), 200, fill=dark)
for i in range(4):
    p = 344 + i * 112
    d.rounded_rectangle((p - 18, 176, p + 18, 848), 18, fill=accent)
    d.rounded_rectangle((176, p - 18, 848, p + 18), 18, fill=accent)
d.rounded_rectangle((264, 264, 760, 760), 72, fill=accent)
d.rounded_rectangle((328, 328, 696, 696), 40, fill=dark)
d.line([(384, 516), (452, 516), (488, 428), (540, 600), (576, 516), (640, 516)], fill=white, width=30, joint="curve")

img.save(here / "icon.png")
img.save(here / "icon.ico", sizes=[(n, n) for n in (16, 24, 32, 48, 64, 128, 256)])
if shutil.which("iconutil"):
    with tempfile.TemporaryDirectory() as tmp:
        iconset = pathlib.Path(tmp) / "icon.iconset"
        iconset.mkdir()
        for n in (16, 32, 128, 256, 512):
            img.resize((n, n), Image.LANCZOS).save(iconset / f"icon_{n}x{n}.png")
            img.resize((n * 2, n * 2), Image.LANCZOS).save(iconset / f"icon_{n}x{n}@2x.png")
        subprocess.run(["iconutil", "-c", "icns", "-o", str(here / "icon.icns"), str(iconset)], check=True)
