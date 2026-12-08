"""Responsive smoke test for the site. Run: python3 site/tests/responsive.py
Needs: pip install playwright && playwright install chromium
Fails on horizontal scroll, clipped tree nodes, or console errors (except font loading)."""
import asyncio, pathlib, sys
from playwright.async_api import async_playwright

URL = (pathlib.Path(__file__).resolve().parents[1] / "index.html").as_uri()
WIDTHS = [(1440, 900), (1100, 800), (900, 800), (820, 1000), (640, 900), (390, 800), (320, 640)]

async def main():
    bad = []
    async with async_playwright() as p:
        b = await p.chromium.launch()
        for w, h in WIDTHS:
            pg = await b.new_page(viewport={"width": w, "height": h})
            errs = []
            pg.on("pageerror", lambda e: errs.append(str(e)))
            await pg.goto(URL)
            await pg.wait_for_timeout(300)
            if await pg.evaluate("document.documentElement.scrollWidth") > w:
                bad.append(f"{w}: horizontal scroll")
            fan_visible = await pg.evaluate("getComputedStyle(document.querySelector('#fan')).display !== 'none'")
            if fan_visible:
                await pg.click(".nd[data-b='5'][data-n='4']", force=True)
                await pg.wait_for_timeout(1000)
                clipped = await pg.evaluate("""()=>{const f=document.querySelector('#fan').getBoundingClientRect();
                  return [...document.querySelectorAll('.nd')].filter(e=>{const r=e.getBoundingClientRect();
                  return r.left<f.left||r.right>f.right||r.top<f.top||r.bottom>f.bottom}).map(e=>e.textContent)}""")
                if clipped:
                    bad.append(f"{w}: clipped nodes {clipped}")
            else:
                await pg.click(".tabs button:nth-child(2)")
                if not await pg.is_visible(".list li"):
                    bad.append(f"{w}: tab list not visible")
            tap = await pg.evaluate("""()=>[...document.querySelectorAll('.btn,.tabs button,.os button,.list button')]
               .filter(e=>e.offsetParent&&e.getBoundingClientRect().height<36).map(e=>e.textContent.trim())""")
            if tap:
                bad.append(f"{w}: tap targets under 36px {tap}")
            if errs:
                bad.append(f"{w}: js errors {errs}")
            print(("ok  " if not [x for x in bad if x.startswith(str(w))] else "FAIL"), w, "x", h, "fan" if fan_visible else "tabs")
        await b.close()
    if bad:
        print("\n".join(bad)); sys.exit(1)

asyncio.run(main())
