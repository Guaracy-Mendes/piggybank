#!/usr/bin/env python3
"""Portal internationalization tooling (ADR 0003, P6). English source text is the key; pt-BR and es-MX catalogues live
in apps/<portal>/src/locales/<locale>.json.

  python3 scripts/i18n.py wrap <file.tsx>...   wrap plain user-facing text in t() (conservative; never touches code)
  python3 scripts/i18n.py missing <portal>     print keys without a pt-BR or es-MX translation (JSON)
  python3 scripts/i18n.py check [portal...]    fail on missing, unused or mismatched translations, or unwrapped text
  python3 scripts/i18n.py prune <portal>       remove catalogue entries no source uses any more

`check` is part of `make ui-sources`. Text that is not user-facing (brand names, codes, units) is listed in
apps/<portal>/src/locales/untranslated.json with a reason.
"""
from __future__ import annotations
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PORTALS = {
    "customer": ROOT / "apps/customer-web/src",
    "workforce": ROOT / "apps/staff-web/src",
    "mobile": ROOT / "apps/mobile/src",  # the native app has its own small i18n module, not web-core
}
LOCALES = ["pt-BR", "es-MX"]
DISPLAY_ATTRIBUTES = r"placeholder|aria-label|title|alt|label|eyebrow|description|sub|caption|hint|heading|text|accessibilityLabel|accessibilityHint"
MESSAGE_CALLS = r"setError|setNotice|notify|setCodeInfo|setMessage|setInfo|setProblem|window\.confirm|confirm|alert"
CODE_MARKERS = ("=", ";", "&&", "||", "=>", "(", ")", "${", "`")


def normalize(text: str) -> str:
    return re.sub(r"\s+", " ", text).strip()


def user_text(text: str) -> bool:
    """Natural-language text worth translating (letters, not code)."""
    text = normalize(text)
    return bool(re.search(r"[A-Za-zÀ-ÿ]{2}", text)) and not any(m in text for m in CODE_MARKERS)


def jsx_text(text: str) -> bool:
    """JSX children are never code, so parentheses are fine there ("Receipt time (UTC)"); assignments are not."""
    text = normalize(text)
    if text.startswith(")") or text.endswith("("):
        return False  # the tail of one JSX branch and the head of the next: `) : items.length ? (`
    # A semicolon between words is prose ("simulated; no real securities"); one ending a statement is code.
    code = re.sub(r"(?<=\S); (?=[a-z\u00C0-\u00FF])", ", ", text)
    return bool(re.search(r"[A-Za-z\u00C0-\u00FF]{2}", text)) and not any(m in code for m in ("=", ";", "&&", "||", "${", "`"))


def quote(text: str) -> str:
    return json.dumps(text, ensure_ascii=False)


CORE = ROOT / "packages/web-core/src"  # shared components: rendered by both portals, so in both catalogues


def sources(portal: Path):
    found = []
    roots = (portal,) if portal == PORTALS["mobile"] else (portal, CORE)
    for root in roots:
        found += sorted(p for p in root.rglob("*.tsx") if p.name != "entry-server.tsx")
        found += sorted(p for p in root.rglob("*.ts") if "locales" not in p.parts and not p.name.endswith(".d.ts"))
    return found


# Text between a tag's ">" and the next "<": not the ">" of "=>" or "->", and not a name glued to "<Identifier"
# (a generic type such as Promise<void>), so TypeScript types and arrow functions are never mistaken for JSX text.
ENTITY = re.compile(r"&(?:[a-zA-Z]+|#\d+|#x[0-9a-fA-F]+);")  # HTML entities, not a literal ampersand
JSX_TEXT = re.compile(r"(?<![=\-])>(\s*)([^<>{}]+?)(\s*)<(?=/|[A-Za-z])")


def generic_type(match: re.Match) -> bool:
    return match.group(3) == "" and re.search(r"[A-Za-z0-9_]$", match.group(2)) is not None and match.string[match.end():match.end() + 1].islower()
ATTRIBUTE = re.compile(r'\b(' + DISPLAY_ATTRIBUTES + r')="([^"]*)"')
CALL = re.compile(r"\b(" + MESSAGE_CALLS + r')\(\s*"((?:[^"\\]|\\.)*)"')


def wrap(path: Path) -> int:
    source = path.read_text()
    code = re.sub(r"import \{[^}]*\} from [^;]+;", "", source)  # the import of t itself is not a shadow
    if re.search(r"import \{[^}]*\bt as tr\b", source):
        shadowed = True
    elif re.search(r"import \{[^}]*(?<![\w.])t\s*[,}]", source):
        shadowed = False
    else:
        shadowed = re.search(r"(?<![\w.])t\s*(=|=>|,|\))|\(\s*t\s*[,)]", code) is not None
    name = "tr" if shadowed else "t"
    changes = 0

    def jsx(match: re.Match) -> str:
        nonlocal changes
        lead, text, tail = match.groups()
        if not jsx_text(text) or ENTITY.search(text) or generic_type(match):
            return match.group(0)
        changes += 1
        return f">{lead}{{{name}({quote(normalize(text))})}}{tail}<"

    def attribute(match: re.Match) -> str:
        nonlocal changes
        attr, text = match.groups()
        if not user_text(text):
            return match.group(0)
        changes += 1
        return f"{attr}={{{name}({quote(normalize(text))})}}"

    def call(match: re.Match) -> str:
        nonlocal changes
        function, text = match.groups()
        if not user_text(json.loads(f'"{text}"')):
            return match.group(0)
        changes += 1
        return f"{function}({name}({quote(json.loads(chr(34) + text + chr(34)))})"

    result = JSX_TEXT.sub(jsx, source)
    result = ATTRIBUTE.sub(attribute, result)
    result = CALL.sub(call, result)
    if changes:
        binding = "t as tr" if shadowed else "t"
        existing = re.search(r'import \{([^}]*)\} from "@piggybank/web-core";', result)
        if existing and not re.search(rf"\b{re.escape(binding)}\b", existing.group(1)):
            names = existing.group(1).rstrip().rstrip(",")
            result = result.replace(existing.group(0), f'import {{{names}, {binding} }} from "@piggybank/web-core";', 1)
        elif not existing:
            result = f'import {{ {binding} }} from "@piggybank/web-core";\n' + result
        path.write_text(result)
    return changes


KEY = re.compile(r'\b(?:t|tr|msg)\(\s*("(?:[^"\\]|\\.)*")')


def keys(portal: Path) -> set[str]:
    found = set()
    for path in sources(portal):
        for literal in KEY.findall(path.read_text()):
            found.add(json.loads(literal))
    return found


def placeholders(text: str) -> set[str]:
    return set(re.findall(r"\{(\w+)\}", text))


def catalogue(portal: Path, locale: str) -> dict:
    path = portal / "locales" / f"{locale}.json"
    return json.loads(path.read_text()) if path.exists() else {}


# Text glued to an expression: "} of {", "> Updated {", "} movements <" (JSX children) or "} vs ${" (a template).
FRAGMENT = re.compile(r"(?<![=\-])([>}])([^<>{}]*?[A-Za-z]{2}[^<>{}]*?)([<{])")
KEYWORDS = {"finally", "else", "catch", "try", "return", "as const", "satisfies"}
# An English literal chosen at render time: `cond ? "Closed" : "Active"`, `value ?? "None"`, `"Linked to " + id`.
CHOSEN = re.compile(r'(?:\?|:|\|\||\?\?|\+)\s*"([A-Z][^"]*[a-z][^"]*)"|"([A-Z][^"]*[a-z][^"]* )"\s*\+')
# Lowercase words chosen at render time: `self ? "customer self-service" : "staff-assisted"`, `" · signals: " + list`.
CHOSEN_LOWER = re.compile(r'(?:\?|:|\?\?|\|\|)\s*"([a-z][a-z-]*(?: [a-z-]+)+)"(?=\s*[:)}\n])|"([^"\w]*[a-z]{3,}[^"]*: )"\s*\+')


TEMPLATE = re.compile(r"`((?:[^`\\]|\\.)*)`")
PLACEHOLDER = re.compile(r"\$\{(?:[^{}]|\{[^{}]*\})*\}")
CODE_CONTEXT = re.compile(r"(cookie|font|className|key|href|to|id|htmlFor|d|viewBox|transform|style|data-[\w-]+|navigate|stableKey|doneKey|fetch|GET|POST|PUT|PATCH|DELETE|Key|path)\s*[=(:]\s*\{?\s*$|\bt\(\s*$|\btr\(\s*$")


# A whole sentence handed to a helper or returned for display: `act(call, "Restriction lifted.")`, `return "Saved."`.
# A label in a navigation/tab tuple: ["save", "Savings & vaults", ...] or ["/cases", "Review queues", ...]. Wrap it in msg() and render it with t(label).
TUPLE = re.compile(r'\[\s*"[\w/-]*",\s*"([A-Z][A-Za-z &,\'-]*[A-Za-z])"')
SENTENCE = re.compile(r'(?:[(,]|\breturn)\s*"([A-Z][^"\n]*?[a-z][^"\n]*?[.!?…])"\s*(?=[,);]|$)', re.M)


def template_text(source: str, match: re.Match) -> str | None:
    """An English template literal: words outside its ${} placeholders, and not a class name, path or key."""
    body = match.group(1)
    words = PLACEHOLDER.sub(" ", body).strip()
    before = source[max(0, match.start() - 60) : match.start()]
    if not re.search(r"[A-Za-z]{2,}", words) or CODE_CONTEXT.search(before):
        return None
    if words.startswith(("/", "#", "?", "pb:", "pb_", "http", "url(", "conic-gradient(")) or re.match(r"M\s*$|M[\d\s]", words):
        return None  # paths, URLs, storage keys, CSS values and SVG paths
    if re.fullmatch(r"[\w.:/@-]+", words) and not re.search(r"[A-Z][a-z]", words):
        return None  # a single code-like token: a unit, key or identifier
    return normalize(body)


def fragment_text(match: re.Match) -> str | None:
    if match.group(1) != "}" and match.group(3) != "{":
        return None  # plain JSX text: JSX_TEXT covers it
    value = normalize(match.group(2))
    if re.fullmatch(r"[:,] [a-z]+(?: [a-z]+)*", value):
        value = value[2:]  # "{date}: expected {amount}" or "{a}, actual {b}": the words after the separator are text
    # "attempt(s) left" and "Earlier versions (" + "{count})" are text; other parentheses are code
    plain = value.replace("(s)", "").removesuffix("(").removeprefix(")")
    if re.fullmatch(r"[A-Z][A-Za-z ]*[a-z]:", value):
        plain = plain[:-1]  # a label glued to its value: "Disposition: {x}" (a type annotation is lowercase)
    if re.match(r"(export|function|return|const|let|if|async|await|new)\b", value):
        return None
    if value in KEYWORDS or "\\" in value or value[:1] in "/,.?:|&" or any(c in plain for c in "\"';=()`:") or "&&" in value:
        return None
    return value if re.search(r"[A-Za-z]{2}", value) else None


def blank(match: re.Match) -> str:
    return re.sub(r"[^\n]", " ", match.group(0))


COMMENT = re.compile(r"/\*[\s\S]*?\*/|(?<![:\"'\\])//[^\n]*|\{/\*[\s\S]*?\*/\}")
SVG_PATH = re.compile(r"[MmLlHhVvCcSsQqTtAaZz0-9 .,\-]+")


def masked(source: str) -> str:
    """Blanks comments and the text of t()/msg() literals (keeping offsets and lines), so neither is reported."""
    source = COMMENT.sub(blank, source)
    return KEY.sub(lambda m: m.group(0)[: m.start(1) - m.start()] + '"' + re.sub(r"[^\n]", " ", m.group(1)[1:-1]) + '"', source)


def unwrapped(portal: Path) -> list[str]:
    """User-facing text still rendered without t(): JSX text (alone or around expressions), display attributes and
    English literals chosen at render time. Audit reasons sent to the API (`reason: "..."`) stay in English."""
    path_allowed = portal / "locales/untranslated.json"
    allowed = set(json.loads(path_allowed.read_text())) if path_allowed.exists() else set()
    problems = []
    for path in sources(portal):
        if path.suffix != ".tsx":
            continue
        text = masked(path.read_text())
        where = lambda m: f"{path.relative_to(ROOT)}:{text.count(chr(10), 0, m.start()) + 1}"
        for match in JSX_TEXT.finditer(text):
            value = normalize(match.group(2))
            if jsx_text(value) and not ENTITY.search(value) and not generic_type(match) and value not in allowed:
                problems.append(f"{where(match)}: text {value!r}")
        for match in FRAGMENT.finditer(text):
            value = fragment_text(match)
            if value and value not in allowed:
                problems.append(f"{where(match)}: fragment {value!r}")
        for match in ATTRIBUTE.finditer(text):
            value = normalize(match.group(2))
            if user_text(value) and value not in allowed:
                problems.append(f"{where(match)}: {match.group(1)} {value!r}")
        for match in TEMPLATE.finditer(text):
            value = template_text(text, match)
            if value and value not in allowed:
                problems.append(f"{where(match)}: template {value!r}")
        for match in SENTENCE.finditer(text):
            value = match.group(1)
            line = text[text.rfind("\n", 0, match.start()) + 1 : text.find("\n", match.start())]
            if value not in allowed and "reason:" not in line:
                problems.append(f"{where(match)}: sentence {value!r}")
        for match in CHOSEN.finditer(text):
            value = match.group(1) or match.group(2)
            line = text[text.rfind("\n", 0, match.start()) + 1 : text.find("\n", match.start())]
            if SVG_PATH.fullmatch(value):
                continue  # an icon's SVG path data
            if value.strip() not in allowed and value not in allowed and "reason:" not in line:
                problems.append(f"{where(match)}: literal {value!r}")
        for match in TUPLE.finditer(text):
            if not match.group(1).isupper() and match.group(1) not in allowed:
                problems.append(f"{where(match)}: label {match.group(1)!r}")
        for match in CHOSEN_LOWER.finditer(text):
            value = match.group(1) or match.group(2)
            line = text[text.rfind("\n", 0, match.start()) + 1 : text.find("\n", match.start())]
            if value.strip() not in allowed and value not in allowed and "reason:" not in line:
                problems.append(f"{where(match)}: literal {value!r}")
    return problems


CONTRACT = ROOT / "contracts/openapi/implemented.json"


def contract_codes() -> set[str]:
    """Every enum code in the API contract (UPPER_SNAKE values; lowercase values are protocol tokens, not text)."""
    codes: set[str] = set()

    def walk(node):
        if isinstance(node, dict):
            if isinstance(node.get("enum"), list):
                codes.update(v for v in node["enum"] if isinstance(v, str) and re.fullmatch(r"[A-Z][A-Z0-9_]*", v))
            for value in node.values():
                walk(value)
        elif isinstance(node, list):
            for value in node:
                walk(value)

    walk(json.loads(CONTRACT.read_text()))
    return codes


VOCABULARY = re.compile(
    r"\b(?:state|status|kind|side|order_type|type|action|outcome|direction|cadence|channel|purpose|category|decision|level"
    r"|severity|mode|unit|reason|frequency|tier|operation|role)\s+IN\s*\(([^)]*)\)",
    re.I,
)


def database_codes() -> set[str]:
    """State vocabularies in the migrations' CHECK constraints: the consumer endpoints return them without a contract enum."""
    codes: set[str] = set()
    for path in sorted((ROOT / "migrations").glob("*.sql")):
        for match in VOCABULARY.finditer(path.read_text()):
            codes.update(re.findall(r"'([A-Z][A-Z0-9_]+)'", match.group(1)))
    return codes


def enum_problems(name: str) -> list[str]:
    """Enum codes the web portals show through enumLabel()/enumWords() need a label in each shared catalogue."""
    codes = contract_codes() | database_codes()
    problems = []
    catalogues = {l: json.loads((CORE / "locales" / f"enums.{l}.json").read_text()) for l in LOCALES}
    for locale, values in catalogues.items():
        problems += [f"{name} {locale}: enum code {c} has no label" for c in sorted(codes) if not values.get(c)]
        # Codes outside the contract (posting kinds, next actions) are welcome, but every locale labels the same set.
        others = set().union(*catalogues.values()) - set(values)
        problems += [f"{name} {locale}: enum code {c} is labelled in another locale only" for c in sorted(others)]
    return problems


def main() -> None:
    if len(sys.argv) < 2:
        raise SystemExit(__doc__)
    command, args = sys.argv[1], sys.argv[2:]
    if command == "wrap":
        total = sum(wrap(Path(a)) for a in args)
        print(f"Wrapped {total} user-facing strings in {len(args)} file(s).")
    elif command == "missing":
        portal = PORTALS[args[0]]
        out = {}
        for key in sorted(keys(portal)):
            missing = [l for l in LOCALES if not catalogue(portal, l).get(key)]
            if missing:
                out[key] = missing
        print(json.dumps(out, ensure_ascii=False, indent=2))
    elif command == "prune":
        portal = PORTALS[args[0]]
        used = keys(portal)
        for locale in LOCALES:
            path = portal / "locales" / f"{locale}.json"
            values = catalogue(portal, locale)
            kept = {k: v for k, v in sorted(values.items()) if k in used}
            path.write_text(json.dumps(kept, ensure_ascii=False, indent=2) + "\n")
            print(f"{locale}: removed {len(values) - len(kept)} unused entries")
    elif command == "check":
        failures = []
        for name in args or list(PORTALS):
            portal = PORTALS[name]
            used = keys(portal)
            for locale in LOCALES:
                values = catalogue(portal, locale)
                failures += [f"{name} {locale}: missing translation for {k!r}" for k in sorted(used) if not values.get(k)]
                failures += [f"{name} {locale}: unused entry {k!r} (run prune)" for k in sorted(set(values) - used)]
                failures += [
                    f"{name} {locale}: placeholders differ in {k!r}"
                    for k, v in sorted(values.items())
                    if k in used and v and placeholders(k) != placeholders(v)
                ]
            failures += [f"{name}: unwrapped {p}" for p in unwrapped(portal)]
            if name != "mobile":
                failures += enum_problems(name)
            print(f"{name}: {len(used)} translated strings checked in {', '.join(LOCALES)}.")
        if failures:
            print("\n".join(failures[:60]) + (f"\n... and {len(failures) - 60} more" if len(failures) > 60 else ""))
            raise SystemExit(f"i18n check failed: {len(failures)} problem(s)")
        print("i18n check passed.")
    else:
        raise SystemExit(__doc__)


if __name__ == "__main__":
    main()
