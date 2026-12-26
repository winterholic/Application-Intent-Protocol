#!/usr/bin/env python3
"""Plays the user's browser against a Keycloak login page: opens the authorization URL, submits the login form and prints the
`code` and `state` Keycloak appends to the redirect URI as JSON. The redirect itself is never followed.

usage: browser.py AUTHORIZE_URL USERNAME PASSWORD
"""
import html
import http.cookiejar
import json
import re
import sys
import urllib.error
import urllib.parse
import urllib.request


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        return None


def main() -> int:
    url, username, password = sys.argv[1:4]
    # A browser treats a loopback http origin as secure for `Secure` cookies; the stdlib jar needs to be told so.
    jar = http.cookiejar.CookieJar(http.cookiejar.DefaultCookiePolicy(secure_protocols=("https", "http")))
    opener = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(jar), NoRedirect())
    page = opener.open(url, timeout=20).read().decode()
    match = re.search(r'<form[^>]*id="kc-form-login"[^>]*action="([^"]+)"', page) or re.search(r'<form[^>]*action="([^"]+)"[^>]*id="kc-form-login"', page)
    if not match:
        print(json.dumps({"error": "no login form", "page": page[:300]}))
        return 2
    action = html.unescape(match.group(1))
    data = urllib.parse.urlencode({"username": username, "password": password, "credentialId": ""}).encode()
    try:
        opener.open(urllib.request.Request(action, data=data), timeout=20)
    except urllib.error.HTTPError as redirect:
        if redirect.code not in (302, 303):
            print(json.dumps({"error": f"login answered {redirect.code}"}))
            return 3
        location = redirect.headers.get("Location", "")
        query = urllib.parse.parse_qs(urllib.parse.urlsplit(location).query)
        if "code" not in query:
            print(json.dumps({"error": "no code", "location": location.split("?")[0], "query": sorted(query)}))
            return 4
        print(json.dumps({"code": query["code"][0], "state": query.get("state", [""])[0], "redirect": location.split("?")[0]}))
        return 0
    print(json.dumps({"error": "login did not redirect"}))
    return 5


sys.exit(main())
