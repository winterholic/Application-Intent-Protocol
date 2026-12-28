"""Browser-only UI journey. Node owns the fixture and independent SQL oracle."""
import json
import sys
from playwright.sync_api import sync_playwright, expect

config = json.load(sys.stdin)
with sync_playwright() as playwright:
    browser = playwright.chromium.launch()
    try:
        page = browser.new_page()
        errors = []
        page.on("pageerror", lambda error: errors.append(str(error)))
        page.goto(config["url"])
        def click(selector):
            page.locator(selector).click()
            expect(page.locator("#status")).to_have_text("Ready", timeout=15000)
        def rows(expected):
            expect(page.locator("#rows tr")).to_have_count(len(expected))
            for i, (label, category, quantity) in enumerate(expected):
                expect(page.locator("#rows tr").nth(i).locator("td")).to_have_text([label, category, quantity])
        def summary(expected):
            expect(page.locator("#summary li")).to_have_text(expected)
        def sign_in(token):
            page.locator("#credential").fill(token)
            click("#login")
            expect(page.locator("#session")).to_have_text("Steward 42")
        sign_in(config["token"])
        rows([("Circular saw", "wood", "9"), ("Lathe", "metal", "7")])
        summary(["wood|2|14", "metal|2|10"])
        click("#next")
        rows([("Hand plane", "wood", "5"), ("Vise", "metal", "3")])
        page.locator("#filter").select_option("metal")
        rows([("Lathe", "metal", "7"), ("Vise", "metal", "3")])
        page.locator("#filter").select_option("")
        rows([("Circular saw", "wood", "9"), ("Lathe", "metal", "7")])
        page.locator("#profile").fill("Riley")
        click("#save-profile")
        expect(page.locator("#profile")).to_have_value("Riley")
        page.locator("#label").fill("Drill")
        page.locator("#category").select_option("metal")
        page.locator("#quantity").fill("12")
        click("#create")
        rows([("Drill", "metal", "12"), ("Circular saw", "wood", "9")])
        summary(["metal|3|22", "wood|2|14"])
        page.get_by_role("button", name="Drill", exact=True).click()
        page.locator("#label").fill("Bench drill")
        page.locator("#quantity").fill("11")
        click("#update")
        rows([("Bench drill", "metal", "11"), ("Circular saw", "wood", "9")])
        summary(["metal|3|21", "wood|2|14"])
        click("#refresh")
        rows([("Bench drill", "metal", "11"), ("Circular saw", "wood", "9")])
        page.get_by_role("button", name="Bench drill", exact=True).click()
        click("#retire")
        rows([("Circular saw", "wood", "9"), ("Lathe", "metal", "7")])
        summary(["wood|2|14", "metal|2|10"])
        click("#logout")
        expect(page.locator("#session")).to_have_text("Signed out")
        expect(page.locator("#workspace")).to_be_hidden()
        sign_in(config["token"])
        expect(page.locator("#profile")).to_have_value("Riley")
        rows([("Circular saw", "wood", "9"), ("Lathe", "metal", "7")])
        assert not errors, errors
        print("Independent browser UI workflow passed")
    finally:
        browser.close()
