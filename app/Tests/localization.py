"""Checks the app's language files. Run from the repository root.

Every app/Resources/<code>.lproj must have the keys of en.lproj, the same
values (%@, %lld, ...) in each text, and the plural forms its language needs.
The languages must match Info.plist and the command-line texts in src/messages,
and no translated text may be left in the Swift sources.
"""
import json
import plistlib
import re
import subprocess
import sys
import unicodedata
from collections import Counter
from pathlib import Path

resources = Path("app/Resources")
base = "en"
problems = []

# CLDR plural forms for whole numbers. A language not listed uses one and other.
# The large-number `many` of French, Italian, Spanish, Portuguese and Catalan is
# left out: macOS uses `other` there.
FORMS = {
    **dict.fromkeys(("id", "ja", "ko", "vi", "zh-Hans", "zh-Hant"), {"other"}),
    **dict.fromkeys(("cs", "hr", "lt", "sk"), {"one", "few", "other"}),
    **dict.fromkeys(("pl", "ru"), {"one", "few", "many", "other"}),
    **dict.fromkeys(("ga", "mt"), {"one", "two", "few", "many", "other"}),
    **dict.fromkeys(("ar", "cy"), {"zero", "one", "two", "few", "many", "other"}),
    "he": {"one", "two", "other"},
    "lv": {"zero", "one", "other"},
    "sl": {"one", "two", "few", "other"},
}
# Forms that mean one exact number and may spell it out ("both files"). In other
# languages `one` also covers 0 or 21, so its text must show the number.
EXACT = {
    "en": {"zero", "one"},
    "ar": {"zero", "one", "two"},
    "cy": {"zero", "one", "two"},
    "ga": {"zero", "one", "two"},
    "he": {"zero", "one", "two"},
    "lv": set(),
    "mt": {"zero", "one", "two"},
}
RIGHT_TO_LEFT = {"ar", "fa", "he", "ur"}
# The writing of each language not in Latin letters, as Unicode names it. Latin
# words such as Git may appear in all of them.
SCRIPTS = {
    "am": {"ETHIOPIC"}, "ar": {"ARABIC"}, "bn": {"BENGALI"}, "el": {"GREEK"},
    "fa": {"ARABIC"}, "he": {"HEBREW"}, "hi": {"DEVANAGARI"},
    "ja": {"CJK", "IDEOGRAPHIC", "HIRAGANA", "KATAKANA", "KATAKANA-HIRAGANA"}, "ko": {"HANGUL"},
    "ru": {"CYRILLIC"}, "ur": {"ARABIC"}, "zh-Hans": {"CJK"}, "zh-Hant": {"CJK"},
}
SPEC = re.compile(r"%(?:(\d+)\$)?([-+ #0]*\d*(?:\.\d+)?(?:hh|h|ll|l|q|L|z|t|j)?[@dDiuUxXoOfeEgGcCsSpaAF]|#@\w+@|%)")


def specs(text, where):
    """The values a text uses, as (position, type), whatever their order."""
    found, plain, numbered = [], 0, False
    for match in SPEC.finditer(text):
        position, kind = match.groups()
        if kind == "%":
            continue
        if position:
            numbered = True
        else:
            plain += 1
        found.append((int(position) if position else plain, kind))
    if plain and numbered:
        problems.append(f"{where}: mixes %@ and %1$@")
    if "%" in SPEC.sub("", text):
        problems.append(f"{where}: stray %")
    return sorted(found)


def blank(text):
    """Whether a text shows nothing: only spaces and invisible marks."""
    return all(letter.isspace() or unicodedata.category(letter) == "Cf" for letter in text)


def needs_mark(text):
    """Whether a line of a right-to-left text starts with a Latin word or a
    value. macOS takes the direction of a line from its first letter, so such a
    line would be laid out left to right unless it starts with the mark U+200F."""
    return any(map(line_needs_mark, text.splitlines()))


def line_needs_mark(text):
    first = next((match for match in SPEC.finditer(text) if match[2] != "%"), None)
    before = text[:first.start()] if first else text
    if first and not any(unicodedata.bidirectional(letter) in ("L", "R", "AL") for letter in before):
        # The value may be in either direction; alone, it can choose its own.
        return any(not letter.isspace() for letter in before + text[first.end():])
    strong = [direction for direction in map(unicodedata.bidirectional, SPEC.sub("", text)) if direction in ("L", "R", "AL")]
    return strong[:1] == ["L"] and len(set(strong)) > 1


def strings(language):
    path = resources / f"{language}.lproj" / "Localizable.strings"
    return json.loads(subprocess.check_output(["plutil", "-convert", "json", "-o", "-", str(path)]))


def plurals(language):
    return plistlib.loads((resources / f"{language}.lproj" / "Localizable.stringsdict").read_bytes())


def forms(entry):
    return {name: text for name, text in entry.items() if not name.startswith("NSString")}


def same_script(language, texts):
    """Finds letters of a writing the language does not use."""
    for where, text in texts:
        for word in re.findall(r"\w+", text):
            scripts = {unicodedata.name(letter, "?").split()[0] for letter in word if letter.isalpha()}
            # The last three are signs such as the one in "nº".
            if scripts - {"LATIN", "FEMININE", "MASCULINE", "MODIFIER"} - SCRIPTS.get(language, set()):
                problems.append(f"{language}: {where!r}: {word!r} has letters of another language")


def same_names(language, what, expected, found):
    problems.extend(f"{language}: missing {what} {name!r}" for name in sorted(expected - found))
    problems.extend(f"{language}: unknown {what} {name!r}" for name in sorted(found - expected))


def check(language, english, english_plurals):
    texts, entries = strings(language), plurals(language)
    same_names(language, "key", english.keys(), texts.keys())
    same_names(language, "plural key", english_plurals.keys(), entries.keys())
    for key in sorted(texts.keys() & entries.keys()):
        problems.append(f"{language}: {key!r} is both a string and a plural entry")
    for key in sorted(english.keys() & texts.keys()):
        where = f"{language}: {key!r}"
        if blank(texts[key]):
            problems.append(f"{where}: empty")
        if specs(texts[key], where) != specs(key, where):
            problems.append(f"{where}: the values differ from the key's")
        if language in RIGHT_TO_LEFT and needs_mark(texts[key]):
            problems.append(f"{where}: must start with \\U200F, see app/README.md")
    for key in sorted(english_plurals.keys() & entries.keys()):
        check_plural(language, key, english_plurals[key], entries[key])


def check_plural(language, key, english, entry):
    where = f"{language}: {key!r}"
    if entry.keys() != english.keys():
        problems.append(f"{where}: plural variables differ")
        return
    name = "NSStringLocalizedFormatKey"
    if specs(entry[name], where) != specs(english[name], where):
        problems.append(f"{where}: the format has other values")
    for variable in english.keys() - {name}:
        source, target = english[variable], entry[variable]
        for field in ("NSStringFormatSpecTypeKey", "NSStringFormatValueTypeKey"):
            if source.get(field) != target.get(field):
                problems.append(f"{where}: {field} differs")
        texts = forms(target)
        whole = [re.sub(rf"%(\d+\$)?#@{variable}@", lambda _: text, entry[name]) for text in texts.values()]
        if language in RIGHT_TO_LEFT and any(map(needs_mark, whole)):
            problems.append(f"{where}: the format must start with &#x200F;, see app/README.md")
        needed = FORMS.get(language, {"one", "other"})
        # Any language may have its own text for no files at all.
        if texts.keys() - (forms(source).keys() & {"zero"}) != needed - (forms(source).keys() & {"zero"}):
            problems.append(f"{where}: forms are {sorted(texts)}, expected {sorted(needed)}")
        wanted = specs(forms(source)["other"], where)
        # What the English text for one item shows, every form shows: a form for
        # an exact number may only leave out the number itself.
        least = Counter(specs(forms(source)["one"], where))
        for form, text in texts.items():
            found = specs(text, f"{where} ({form})")
            exact = form in EXACT.get(language, {"zero"})
            if blank(text):
                problems.append(f"{where} ({form}): empty")
            if found != wanted and not (exact and not least - Counter(found) and not Counter(found) - Counter(wanted)):
                problems.append(f"{where} ({form}): the values differ from the English ones")


def literals(source):
    """The string literals of a Swift source, without comments and interpolations."""
    i, n = 0, len(source)
    while i < n:
        if source.startswith("//", i):
            while i < n and source[i] != "\n":
                i += 1
        elif source.startswith("/*", i):
            i = source.index("*/", i) + 2
        elif source.startswith('"""', i):
            end = source.index('"""', i + 3)
            yield i, source[i + 3:end]
            i = end + 3
        elif source[i] == '"':
            j, out = i + 1, ""
            while source[j] != '"':
                if source.startswith("\\(", j):
                    k, depth = j + 2, 1
                    while depth:
                        if source[k] == "(":
                            depth += 1
                        elif source[k] == ")":
                            depth -= 1
                        elif source[k] == '"':
                            k += 1
                            while source[k] != '"':
                                k += 2 if source[k] == "\\" else 1
                        k += 1
                    j = k
                elif source[j] == "\\":
                    j += 2
                else:
                    out += source[j]
                    j += 1
            yield i, out
            i = j + 1
        else:
            i += 1


languages = sorted(path.stem for path in resources.glob("*.lproj"))
for language in languages:
    for name in ("Localizable.strings", "Localizable.stringsdict"):
        if not (resources / f"{language}.lproj" / name).is_file():
            sys.exit(f"{language}.lproj/{name} is missing")
declared = plistlib.loads(Path("app/Info.plist").read_bytes())["CFBundleLocalizations"]
same_names("Info.plist", "language", set(languages), set(declared))
messages = {path.stem for path in Path("src/messages").glob("*.json")}
same_names("src/messages", "language", set(languages) - {base}, messages)

english, english_plurals = strings(base), plurals(base)
for key, text in english.items():
    if text != key:
        problems.append(f"{base}: the text of {key!r} must be its key")
for language in languages:
    check(language, english, english_plurals)
    same_script(language, strings(language).items())
    same_script(language, ((key, text) for key, entry in plurals(language).items() for value in entry.values()
                           for text in (forms(value).values() if isinstance(value, dict) else [value])))
    if language in messages:
        texts = json.loads(Path(f"src/messages/{language}.json").read_text(encoding="utf-8"))
        same_script(language, texts.items())

# Letters beyond ASCII in a literal are a translated text outside its file.
for path in sorted(Path("app/Sources").glob("*.swift")):
    source = path.read_text(encoding="utf-8")
    for position, text in literals(source):
        if any(letter.isalpha() and not letter.isascii() for letter in text):
            line = source.count("\n", 0, position) + 1
            problems.append(f"{path}:{line}: {text!r} is not an English key")

if problems:
    sys.exit("localization check failed:\n" + "\n".join(problems))
print(f"localization: {len(languages)} languages, {len(english)} strings, {len(english_plurals)} plural entries")
