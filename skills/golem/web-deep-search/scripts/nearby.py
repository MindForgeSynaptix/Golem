"""Hledá nefunkční webovou adresu v jejím okolí: varianty cesty, nadřazené stránky, podobné odkazy.

Použití: python nearby.py ADRESA [--page STRÁNKA] [--find REGEX] [--archive] [--max 40]
Jen čte, nic neukládá. Na adresy v lokální síti nechodí (stejně jako nástroj web).
Návratový kód: 0 něco našel, 1 nic, 2 web přístup odmítl nebo je chybné zadání.
"""
import argparse
import ipaddress
import json
import re
import socket
import sys
import time
import urllib.error
import urllib.parse as up
import urllib.request
import urllib.robotparser
from html.parser import HTMLParser

AGENT = "nearby-link-check/1.0"
TIME_LIMIT = 60          # sekund na celé hledání
PAGE_LIMIT = 2_000_000
STOP = {401, 403, 407, 429, 503}
LOGIN = re.compile(r"(?:^|[/_.-])(?:log-?in|sign-?in|prihlaseni|prihlasit|auth)(?:$|[/_.?-])", re.I)
PAGE_EXT = {"", "html", "htm", "php", "asp", "aspx", "jsp"}


class Blocked(Exception):
    """Web odmítl přístup; obcházet to není naše práce."""


def is_public(host):
    """Vedou všechny adresy hostitele do veřejného internetu? (Ochrana lokální sítě.)"""
    try:
        found = {i[4][0].split("%")[0] for i in socket.getaddrinfo(host, None)}
    except (OSError, UnicodeError):
        return True                                      # neznámé jméno ohlásí až samotný dotaz
    return all(ipaddress.ip_address(a).is_global for a in found)


class PublicRedirects(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        if not is_public(up.urlsplit(newurl).hostname or ""):
            raise PermissionError("presmerovani do lokalni site")
        return super().redirect_request(req, fp, code, msg, headers, newurl)


class Links(HTMLParser):
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.base, self.items, self._href, self._text = None, [], None, []

    def handle_starttag(self, tag, attrs):
        href = dict(attrs).get("href")
        if tag == "base" and href and self.base is None:
            self.base = href
        elif tag == "a" and href:
            self._href, self._text = href.strip(), []

    def handle_data(self, data):
        if self._href is not None:
            self._text.append(data)

    def handle_endtag(self, tag):
        if tag == "a" and self._href is not None:
            self.items.append((self._href, " ".join("".join(self._text).split())))
            self._href = None


def clean(url):
    """Bez #části; mezery a diakritiku zakóduje, už zakódované nechá být."""
    p = up.urlsplit(url.strip())
    if p.scheme not in ("http", "https") or not p.hostname:
        raise ValueError(f"není to webová adresa: {url}")
    return up.urlunsplit((p.scheme, p.netloc, up.quote(p.path or "/", safe="/%:@!$&'()*+,;=~-._"),
                          up.quote(p.query, safe="=&%/?:@!$'()*+,;~-._"), ""))


def site(url):
    host = (up.urlsplit(url).hostname or "").lower()
    return host[4:] if host.startswith("www.") else host


def ext(url):
    name = up.urlsplit(url).path.rsplit("/", 1)[-1]
    return name.rsplit(".", 1)[-1].lower() if "." in name else ""


class Client:
    def __init__(self, limit, delay):
        self.left, self.delay, self.robots = limit, delay, {}
        self.end = time.monotonic() + TIME_LIMIT
        self.opener = urllib.request.build_opener(PublicRedirects)

    def _open(self, url, size):
        if self.left <= 0 or time.monotonic() > self.end:
            self.left = 0
            return None
        if not is_public(up.urlsplit(url).hostname or ""):
            return 0, url, "lokální síť, nepovoleno", b"", "utf-8"
        self.left -= 1
        time.sleep(self.delay)
        req = urllib.request.Request(url, headers={"User-Agent": AGENT, "Accept": "*/*"})
        try:
            with self.opener.open(req, timeout=10) as r:
                return r.status, r.geturl(), r.headers.get_content_type(), r.read(size), \
                    r.headers.get_content_charset() or "utf-8"
        except urllib.error.HTTPError as e:
            e.close()
            return e.code, url, "", b"", "utf-8"
        except (OSError, ValueError, UnicodeError) as e:
            return 0, url, type(e).__name__, b"", "utf-8"

    def rules(self, url):
        root = "{0.scheme}://{0.netloc}".format(up.urlsplit(url))
        if root not in self.robots:
            rp = urllib.robotparser.RobotFileParser()
            r = self._open(root + "/robots.txt", 200_000)
            ok = r and r[0] == 200 and r[2] != "text/html"
            rp.parse(r[3].decode("utf-8", "replace").splitlines() if ok else [])
            self.robots[root] = rp
        return self.robots[root]

    def get(self, url, size=2048):
        """Odpověď, nebo None: zakazuje to robots.txt, nebo došel limit."""
        if not self.rules(url).can_fetch(AGENT, url):
            return None
        r = self._open(url, size)
        if r and (r[0] in STOP or (LOGIN.search(up.urlsplit(r[1]).path) and not LOGIN.search(url))):
            raise Blocked(f"{r[0]} {r[1]}")
        return r


def is_hit(url, r):
    """Skutečný nález? Stránka místo souboru nebo úvodní stránka je skrytá 404."""
    if not r or r[0] != 200:
        return False
    if ext(url) not in PAGE_EXT and r[2] == "text/html":
        return False
    return up.urlsplit(r[1]).path not in ("", "/") or up.urlsplit(url).path in ("", "/")


def variants(url, raw=None, page=None):
    """Blízké adresy, nejpravděpodobnější první. Skládá jen části, které web sám zveřejnil."""
    p = up.urlsplit(url)
    out = []

    def add(path, scheme=p.scheme, host=p.netloc):
        out.append(up.urlunsplit((scheme, host, path, p.query, "")))

    if raw and page and not up.urlsplit(raw).scheme and not raw.startswith("/"):
        parts = up.urlsplit(page).path.split("/")[:-1]
        for n in range(len(parts), 0, -1):
            out.append(up.urljoin(up.urljoin(page, "/".join(parts[:n]) + "/"), raw))
        out.append(up.urljoin(page.split("?")[0].rstrip("/") + "/", raw))
    parts = [s for s in p.path.split("/") if s]
    tail = "/" if p.path.endswith("/") and parts else ""
    for n in range(1, len(parts)):                       # bez 1..n složek od začátku
        add("/" + "/".join(parts[n:]) + tail)
    for i in range(1, len(parts) - 1):                   # bez jedné složky uvnitř
        add("/" + "/".join(parts[:i] + parts[i + 1:]) + tail)
    if parts and not ext(url):
        add(p.path.rstrip("/") if tail else p.path + "/")
    add(p.path, "http" if p.scheme == "https" else "https")
    add(p.path, host=p.netloc[4:] if p.netloc.startswith("www.") else "www." + p.netloc)
    if p.path != p.path.lower():
        add(p.path.lower())
    result = []
    for u in map(clean, out):
        if u != url and u not in result:
            result.append(u)
    return result


def parents(url):
    p = up.urlsplit(url)
    parts = [s for s in p.path.split("/") if s][:-1]
    return [up.urlunsplit((p.scheme, p.netloc, "/" + "".join(s + "/" for s in parts[:n]), "", ""))
            for n in range(len(parts), -1, -1)]


def links(r):
    parser = Links()
    parser.feed(r[3].decode(r[4] if r[4].isascii() else "utf-8", "replace"))
    base = up.urljoin(r[1], parser.base or "")
    for raw, text in parser.items:
        try:
            yield raw, clean(up.urljoin(base, raw)), text
        except ValueError:
            continue                                     # mailto:, javascript: a podobné


def main() -> int:
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    ap = argparse.ArgumentParser(description="Hledá nefunkční webovou adresu v jejím okolí.")
    ap.add_argument("url")
    ap.add_argument("--page", help="stránka, na které odkaz byl")
    ap.add_argument("--find", help="regulární výraz pro text nebo adresu odkazu")
    ap.add_argument("--archive", action="store_true", help="zeptat se i web.archive.org")
    ap.add_argument("--max", type=int, default=40, help="nejvýš tolik dotazů (výchozí 40)")
    ap.add_argument("--delay", type=float, default=0.4, help="pauza mezi dotazy v sekundách")
    a = ap.parse_args()
    try:
        url = clean(a.url)
        page = clean(a.page) if a.page else None
        name = up.unquote(up.urlsplit(url).path.rstrip("/").rsplit("/", 1)[-1])
        find = re.compile(a.find or re.escape(name) or "$^", re.I)
    except (ValueError, re.error) as e:
        print(f"CHYBNÉ ZADÁNÍ {e}")
        return 2

    web, found, near, raw = Client(a.max, a.delay), [], {}, None

    def collect(address):
        """Stáhne stránku, zapamatuje si vyhovující odkazy a vrátí všechny."""
        r = web.get(address, PAGE_LIMIT)
        if not r or r[0] != 200 or r[2] != "text/html":
            return []
        got = list(links(r))
        for _, target, text in got:
            if site(target) == site(url) and find.search(up.unquote(target) + " " + text):
                near.setdefault(target, text)
        return got

    try:
        first = web.get(url)
        if is_hit(url, first):
            print(f"FUNGUJE   {first[1]}  ({first[2]})")
            return 0
        print(f"CHYBÍ     {url}  ({(first[0] or first[2]) if first else 'zakazuje robots.txt nebo došel limit'})")
        if page:
            for href, target, _ in collect(page):
                if target == url:
                    raw = href
                    print(f"V KÓDU    {href}")
                    break
        for v in variants(url, raw, page):
            r = web.get(v)
            if is_hit(v, r):
                found.append(v)
                print(f"NALEZENO  {r[1]}  ({r[2]})")
                break
        if not found:
            for parent in parents(url):
                collect(parent)
            p = up.urlsplit(url)
            root = f"{p.scheme}://{p.netloc}"
            for sm in ((web.rules(url).site_maps() or [])[:2] or [root + "/sitemap.xml"]):
                r = web.get(sm, PAGE_LIMIT) if site(sm) == site(url) else None
                if r and r[0] == 200:
                    for loc in re.findall(r"<loc>\s*([^<\s]+)", r[3].decode("utf-8", "replace")):
                        if find.search(up.unquote(loc)):
                            near.setdefault(loc.replace("&amp;", "&"), "sitemap")
    except Blocked as e:
        print(f"CHRÁNĚNO  {e}\nWeb přístup odmítá nebo chce zpomalit. Použij jiný zdroj.")
        return 2

    near.pop(url, None)
    for target, text in list(near.items())[:30]:
        print(f"V OKOLÍ   {target}  [{text[:60]}] (neotevřeno)")
    if a.archive and not found:
        if up.urlsplit(url).query or "@" in up.urlsplit(url).netloc:
            print("ARCHIV    přeskočeno: adresa může obsahovat soukromé údaje")
        else:
            r = web._open("https://archive.org/wayback/available?url=" + up.quote(url, safe=""), 50_000)
            try:
                snap = json.loads(r[3])["archived_snapshots"].get("closest", {}) if r else {}
            except (ValueError, KeyError):
                snap = {}
            print(f"ARCHIV    {snap.get('url') or 'kopie není'}")
            if snap.get("url"):
                near[snap["url"]] = "archive"
    if web.left <= 0:
        print("ZASTAVENO došel limit dotazů nebo času, okolí není prohledané celé")
    if not (found or near):
        print("NIC       pokračuj krokem 4 dovednosti")
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
