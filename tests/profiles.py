"""Offline panel smoke test. Run python tests/profiles.py with Playwright and Edge."""
from pathlib import Path
import sys

from playwright.sync_api import expect, sync_playwright


HTML = Path(__file__).resolve().parents[1] / "web" / "index.html"
ORIGIN = "http://craftnet.invalid"
# Synthetic memory budgets, not hardware specifications.
CASES = (
    # device, architecture, RAM, available, version
    ("lite", "armv7", 512, 351, "1.12.2"),
    ("lite", "armv7", 512, 352, "1.12.2"),
    ("lite2", "arm64", 1024, 623, "1.12.2"),
    ("mini1", "armv7", 512, 384, "1.12.2"),
    ("mini2", "arm64", 2048, 1300, "1.12.2"),
    ("street", "arm64", 2048, 1300, "1.12.2"),
    ("midi", "arm64", 974, 650, "1.12.2"),
    ("mini3", "arm64", 1399, 1000, "1.12.2"),
    ("mini3pro", "arm64", 1400, 899, "1.12.2"),
    ("station2", "arm64", 1400, 900, "1.16.5"),
    ("station3", "arm64", 2048, 1249, "1.16.5"),
    ("station3", "arm64", 2048, 1250, "1.20.4"),
    ("unknown", "armv7", 2048, 1250, "1.12.2"),
)


def check(browser, device, arch, total, available, target):
    status = dict(
        phase="idle", model="Test " + device, device=device, arch=arch, cores=4,
        total=total, available=available, disk=2048, rss=0, age=None, maxheap=512,
        msg="", installed=[], log=[], ip="192.0.2.4", owner="Player_1", accepted=True,
    )
    errors, launches = [], []

    def stub(route):
        req = route.request
        if req.url == ORIGIN + "/" and req.method == "GET":
            return route.fulfill(path=HTML, content_type="text/html; charset=utf-8")
        if req.url == ORIGIN + "/api" and req.method == "POST":
            payload = req.post_data_json
            if payload["op"] == "status":
                return route.fulfill(json=status)
            if payload["op"] == "catalog":
                return route.fulfill(json={"versions": ["1.20.4", "1.16.5", "1.12.2"]})
            if payload["op"] == "quick":
                launches.append(payload)
                return route.fulfill(json={"ok": True})
            errors.append(payload["op"])
        # Never let the browser contact a real speaker or download a resource.
        return route.abort()

    with browser.new_context(
        viewport={"width": 360, "height": 800}, has_touch=True,
        service_workers="block", reduced_motion="reduce",
    ) as context:
        context.route("**/*", stub)
        page = context.new_page()
        page.on("pageerror", lambda exc: errors.append(str(exc)))
        page.set_default_timeout(3000)
        page.goto(ORIGIN)
        expect(page.locator("#recommended")).to_contain_text(target)
        expect(page.locator("#model")).to_have_text(status["model"])
        expect(page.locator("#version")).to_have_value(target)
        assert page.evaluate("document.body.scrollWidth <= innerWidth")
        assert set(page.locator("#players option").all_text_contents()) <= {"1", "2"}
        button = page.locator("#magic")
        if available < 352:
            if button.is_enabled():
                button.tap()
                expect(page.locator("#error")).to_be_visible()
            assert not launches
        else:
            with page.expect_response(lambda r: r.url == ORIGIN + "/api"
                                      and r.request.post_data_json["op"] == "quick"):
                button.tap()
            assert len(launches) == 1
            q = launches[0]
            assert q["version"] == target and q["users"] == "Player_1"
            assert q["players"] in (1, 2) and q["flat"] and not q["share"]
            if available < 624:
                assert q["lite"] and q["players"] == 1 and q["view"] == 2
        assert not errors, errors


if __name__ == "__main__":
    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel="msedge" if sys.platform == "win32" else None)
        for case in CASES:
            try:
                check(browser, *case)
            except Exception:
                print("Failed profile:", case)
                raise
        browser.close()
        print(f"Passed {len(CASES)} offline profile cases")
