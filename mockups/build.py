#!/usr/bin/env python3
"""Fills the preview with textures from your own Minecraft install.

usage: build.py MODEAM PACK_ID TEXTURE_PACK.zip
The result contains Mojang's textures: keep it local, don't publish it.
"""
import base64, json, pathlib, re, subprocess, sys, tempfile

modeam, pack, second = sys.argv[1:4]
here = pathlib.Path(__file__).parent
PICK = """grass_block dirt stone cobblestone mossy_cobblestone deepslate obsidian
oak_log oak_planks bookshelf crafting_table furnace bricks tnt
gold_ore diamond_ore gold_block diamond_block iron_block redstone_block copper_block
netherrack magma_block glowstone amethyst_block packed_ice pumpkin slime_block""".split()
html = (here / "combined.template.html").read_text()
used = set(PICK) | set(re.findall(r'"([a-z]+(?:_[a-z]+)*)"', html)) & set(
    subprocess.check_output([modeam, "blocks", pack], text=True).split())
tex = {}
with tempfile.TemporaryDirectory() as d:
    for tp, extra in enumerate([[], ["--texture-pack", second]]):
        for b in sorted(used):
            subprocess.check_call([modeam, "block", pack, b, "--out", f"{d}/{tp}", *extra])
            for side in ("top", "left", "right"):
                tex[f"{tp}{b}{side}"] = base64.b64encode(
                    pathlib.Path(f"{d}/{tp}/{b}_{side}.png").read_bytes()).decode()
html = html.replace("/*TEX*/", json.dumps(tex)).replace("/*PICK*/", json.dumps(PICK))
(here / "combined.html").write_text(html)
print(f"{len(used)} blocks, {len(html) // 1024} KB")
