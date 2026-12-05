"""Render all of Vibe Clip's icons from the SVGs in crates/app/assets.

Needs resvg (`cargo install resvg`) and Pillow (`pip install pillow`).

From the drawings:
- glyph.svg: the glyph alone, white on transparent.
- icon-tile.svg: the glyph on a flat near-black tile filling the icon (Windows).
- icon-tile-small.svg: the same with a bolder V, for 32 px and under.
- icon-mac.svg: the same tile with macOS's margins (macOS, and big copies).

It makes:
- icon.ico: the .exe's icon, from icon-tile.svg at each size Windows uses.
- icon-tile-256.png: the window's icon while running (the taskbar's).
- tray/glyph-N.png: the tray, the tile drawn at each size trays use.
- tray/{clipping,recording,streaming}-N.png: the tray while capturing, the
  tile in the state's colour (the app's own: theme.rs) with the V still white.
- glyph-icon/N.png: Linux's icon theme (the tile).
- tray-mac.png: macOS's menu bar (the glyph, a template image).
- glyph.png: the empty library page (the glyph in white, tinted at runtime).
- icon-1024.png and vibe-clip.icns: macOS's icon; discord-logo.png: Discord's art.
"""

import io
import os
import subprocess
import tempfile

from PIL import Image

ASSETS = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "crates", "app", "assets")


def render(svg: str, size: int) -> Image.Image:
    """Draw an SVG at size x size with resvg."""
    with tempfile.TemporaryDirectory() as tmp:
        out = os.path.join(tmp, "out.png")
        subprocess.run(["resvg", "-w", str(size), "-h", str(size), os.path.join(ASSETS, svg), out], check=True)
        with open(out, "rb") as f:
            return Image.open(io.BytesIO(f.read())).convert("RGBA")


def tile_icon(size: int) -> Image.Image:
    """The tile at size, its bolder V at 32 px and under."""
    return render("icon-tile-small.svg" if size <= 32 else "icon-tile.svg", size)


# The tray's capturing states, in the app's colours (theme.rs, DARK).
STATES = {"clipping": (0x3D, 0xD6, 0x8C), "recording": (0xFF, 0x50, 0x50), "streaming": (0xA9, 0x70, 0xFF)}


def tint_tile(tile: Image.Image, rgb: tuple) -> Image.Image:
    """The tile with its near-black plate in rgb, the white V (and its soft
    edges) kept white."""
    plate = 28  # the plate's brightest channel (21, 18, 28)
    out = tile.copy()
    px = out.load()
    for y in range(out.height):
        for x in range(out.width):
            r, g, b, a = px[x, y]
            if a == 0:
                continue
            t = min(max((max(r, g, b) - plate) / (255 - plate), 0.0), 1.0)
            px[x, y] = tuple(round(c * (1 - t) + 255 * t) for c in rgb) + (a,)
    return out


def main() -> None:
    os.makedirs(os.path.join(ASSETS, "tray"), exist_ok=True)
    os.makedirs(os.path.join(ASSETS, "glyph-icon"), exist_ok=True)

    # Windows: the .exe's icon, and the running window's.
    sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
    big = tile_icon(256)
    tiles = [tile_icon(s) for s in sizes]
    big.save(os.path.join(ASSETS, "icon.ico"), sizes=[(s, s) for s in sizes], append_images=tiles[:-1])
    big.save(os.path.join(ASSETS, "icon-tile-256.png"))

    # The tray, at each size it's shown (so Windows never scales it).
    for s in (16, 20, 24, 28, 32, 40, 48, 64):
        tile = tile_icon(s)
        tile.save(os.path.join(ASSETS, "tray", f"glyph-{s}.png"))
        for name, rgb in STATES.items():
            tint_tile(tile, rgb).save(os.path.join(ASSETS, "tray", f"{name}-{s}.png"))

    # Linux's icon theme.
    for s in (16, 22, 24, 32, 48, 64, 96, 128, 192, 256):
        tile_icon(s).save(os.path.join(ASSETS, "glyph-icon", f"{s}.png"))

    # macOS's menu bar: 32 px with 2 px clear round it, as a template (grey + alpha).
    mac = Image.new("RGBA", (36, 36))
    mac.alpha_composite(render("glyph.svg", 32), (2, 2))
    mac.convert("LA").save(os.path.join(ASSETS, "tray-mac.png"))

    # The empty library page: 512 px in the middle of 768, white (tinted at runtime).
    page = Image.new("RGBA", (768, 768))
    page.alpha_composite(render("glyph.svg", 512), (128, 128))
    page.convert("LA").save(os.path.join(ASSETS, "glyph.png"))

    # macOS's icon, and big copies of it.
    icon = render("icon-mac.svg", 1024)
    icon.save(os.path.join(ASSETS, "icon-1024.png"))
    icon.save(os.path.join(ASSETS, "vibe-clip.icns"))

    # Discord's art asset: the tile, square and opaque (Discord rounds it itself).
    tile = render("icon-tile.svg", 1024).crop((24, 24, 1000, 1000)).resize((1024, 1024), Image.LANCZOS)
    flat = Image.new("RGB", (1024, 1024), (21, 18, 28))
    flat.paste(tile, (0, 0), tile)
    flat.save(os.path.join(ASSETS, "discord-logo.png"))
    print("icons written to", os.path.normpath(ASSETS))


if __name__ == "__main__":
    main()
