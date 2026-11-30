"""Literal and renderer-defined CSS colors used as SVG audit evidence."""

import colorsys
import math
import re


# Named sRGB colors and aliases from CSS Color 4.
CSS_NAMES = dict(pair.split("=") for pair in """
aliceblue=f0f8ff antiquewhite=faebd7 aqua=00ffff aquamarine=7fffd4 azure=f0ffff beige=f5f5dc
bisque=ffe4c4 black=000000 blanchedalmond=ffebcd blue=0000ff blueviolet=8a2be2 brown=a52a2a
burlywood=deb887 cadetblue=5f9ea0 chartreuse=7fff00 chocolate=d2691e coral=ff7f50
cornflowerblue=6495ed cornsilk=fff8dc crimson=dc143c cyan=00ffff darkblue=00008b darkcyan=008b8b
darkgoldenrod=b8860b darkgray=a9a9a9 darkgreen=006400 darkgrey=a9a9a9 darkkhaki=bdb76b
darkmagenta=8b008b darkolivegreen=556b2f darkorange=ff8c00 darkorchid=9932cc darkred=8b0000
darksalmon=e9967a darkseagreen=8fbc8f darkslateblue=483d8b darkslategray=2f4f4f
darkslategrey=2f4f4f darkturquoise=00ced1 darkviolet=9400d3 deeppink=ff1493 deepskyblue=00bfff
dimgray=696969 dimgrey=696969 dodgerblue=1e90ff firebrick=b22222 floralwhite=fffaf0
forestgreen=228b22 fuchsia=ff00ff gainsboro=dcdcdc ghostwhite=f8f8ff gold=ffd700 goldenrod=daa520
gray=808080 green=008000 greenyellow=adff2f grey=808080 honeydew=f0fff0 hotpink=ff69b4
indianred=cd5c5c indigo=4b0082 ivory=fffff0 khaki=f0e68c lavender=e6e6fa lavenderblush=fff0f5
lawngreen=7cfc00 lemonchiffon=fffacd lightblue=add8e6 lightcoral=f08080 lightcyan=e0ffff
lightgoldenrodyellow=fafad2 lightgray=d3d3d3 lightgreen=90ee90 lightgrey=d3d3d3 lightpink=ffb6c1
lightsalmon=ffa07a lightseagreen=20b2aa lightskyblue=87cefa lightslategray=778899
lightslategrey=778899 lightsteelblue=b0c4de lightyellow=ffffe0 lime=00ff00 limegreen=32cd32
linen=faf0e6 magenta=ff00ff maroon=800000 mediumaquamarine=66cdaa mediumblue=0000cd
mediumorchid=ba55d3 mediumpurple=9370db mediumseagreen=3cb371 mediumslateblue=7b68ee
mediumspringgreen=00fa9a mediumturquoise=48d1cc mediumvioletred=c71585 midnightblue=191970
mintcream=f5fffa mistyrose=ffe4e1 moccasin=ffe4b5 navajowhite=ffdead navy=000080 oldlace=fdf5e6
olive=808000 olivedrab=6b8e23 orange=ffa500 orangered=ff4500 orchid=da70d6 palegoldenrod=eee8aa
palegreen=98fb98 paleturquoise=afeeee palevioletred=db7093 papayawhip=ffefd5 peachpuff=ffdab9
peru=cd853f pink=ffc0cb plum=dda0dd powderblue=b0e0e6 purple=800080 rebeccapurple=663399
red=ff0000 rosybrown=bc8f8f royalblue=4169e1 saddlebrown=8b4513 salmon=fa8072 sandybrown=f4a460
seagreen=2e8b57 seashell=fff5ee sienna=a0522d silver=c0c0c0 skyblue=87ceeb slateblue=6a5acd
slategray=708090 slategrey=708090 snow=fffafa springgreen=00ff7f steelblue=4682b4 tan=d2b48c
teal=008080 thistle=d8bfd8 tomato=ff6347 turquoise=40e0d0 violet=ee82ee wheat=f5deb3 white=ffffff
whitesmoke=f5f5f5 yellow=ffff00 yellowgreen=9acd32
""".split())
NUMBER = r"[-+]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:[eE][-+]?[0-9]+)?"
CHANNEL = re.compile(f"({NUMBER})([a-z%]*)$", re.I)
HEX = re.compile(r"#[\da-f]+$", re.ASCII | re.I)
FUNCTION = re.compile(r"(rgb|rgba|hsl|hsla)\((.*)\)$", re.I | re.S)
VARIABLE = re.compile(r"\bvar\(", re.I)
VARIABLE_NAME = re.compile(r"\bvar\(\s*(--[-_a-zA-Z0-9]+)\s*(?=[,)])", re.I)
CUSTOM_PROPERTY = re.compile(r"--[-_a-zA-Z0-9]+$")
MAX_VALUE_LENGTH = 4096
MAX_VARIABLE_DEPTH = 16


def channel(value):
    match = CHANNEL.fullmatch(value)
    if not match:
        return None, None
    number = float(match[1])
    return (number, match[2].lower()) if math.isfinite(number) else (None, None)


def unit_interval(token, scale):
    value, unit = channel(token)
    if value is None or unit not in ("", "%"):
        return None
    return min(1.0, max(0.0, value / (100 if unit == "%" else scale)))


def color_components(body):
    if "," in body:
        tokens = [item.strip() for item in body.split(",")]
        if len(tokens) not in (3, 4):
            return None
        return tokens[:3], tokens[3] if len(tokens) == 4 else "1", True
    rgb, slash, alpha = body.partition("/")
    tokens = rgb.split()
    if len(tokens) != 3:
        return None
    return tokens, alpha.strip() if slash else "1", False


def parse_color(value):
    """Return unpremultiplied sRGB and alpha, or None for unresolved paint."""
    if len(value) > MAX_VALUE_LENGTH:
        return None
    value = value.strip().lower()
    if value in {"none", "transparent"}:
        return (0.0,) * 4
    if digits := CSS_NAMES.get(value):
        value = "#" + digits
    if HEX.fullmatch(value) and len(value) in (4, 5, 7, 9):
        digits = value[1:]
        if len(digits) < 5:
            digits = "".join(digit * 2 for digit in digits)
        if len(digits) == 6:
            digits += "ff"
        return tuple(int(digits[i:i + 2], 16) / 255 for i in range(0, 8, 2))
    match = FUNCTION.fullmatch(value)
    if not match or (parts := color_components(match[2])) is None:
        return None
    tokens, alpha_token, legacy = parts
    alpha = unit_interval(alpha_token, 1)
    if alpha is None:
        return None
    if match[1].startswith("rgb"):
        if legacy and len({token.endswith("%") for token in tokens}) != 1:
            return None
        rgb = tuple(unit_interval(token, 255) for token in tokens)
        return None if None in rgb else (*rgb, alpha)
    hue, unit = channel(tokens[0])
    turn = {"": 360, "deg": 360, "grad": 400, "rad": math.tau, "turn": 1}.get(unit)
    if turn is None or any(not token.endswith("%") for token in tokens[1:]):
        return None
    saturation, lightness = (unit_interval(token, 100) for token in tokens[1:])
    if saturation is None or lightness is None:
        return None
    return (*colorsys.hls_to_rgb((hue % turn) / turn, lightness, saturation), alpha)


def expand_variables(value, lookup, work, depth=0):
    """Substitute computed custom properties with bounded nested fallback expansion."""
    if len(value) > MAX_VALUE_LENGTH or depth > MAX_VARIABLE_DEPTH:
        return None
    while match := VARIABLE.search(value):
        work.charge(len(value) + 1)
        start = match.end()
        level = 1
        end = start
        while level and end < len(value):
            level += (value[end] == "(") - (value[end] == ")")
            end += 1
        if level:
            return None
        name, separator, fallback = value[start:end - 1].partition(",")
        name = name.strip()
        if not CUSTOM_PROPERTY.fullmatch(name):
            return None
        replacement = lookup(name)
        if replacement is None and separator:
            replacement = expand_variables(fallback.strip(), lookup, work, depth + 1)
        if replacement is None:
            return None
        value = value[:match.start()] + replacement + value[end:]
        if len(value) > MAX_VALUE_LENGTH:
            return None
    return value


def computed_variables(declared, inherited, work):
    """Resolve custom properties where they are declared, before children inherit them."""
    if not declared:
        return inherited
    resolved = {}
    active = []
    cyclic = set()

    def resolve(name):
        if name in resolved:
            return resolved[name]
        if name not in declared:
            return inherited.get(name)
        if name in active:
            cyclic.update(active[active.index(name):])
            return None
        if len(active) >= MAX_VARIABLE_DEPTH:
            cyclic.update(active)
            return None
        value = declared[name]
        work.charge(len(value) + 1)
        key = value.lower()
        if key in {"inherit", "unset"}:
            result = inherited.get(name)
        elif key in {"initial", "revert", "revert-layer"} or len(value) > MAX_VALUE_LENGTH:
            result = None
        else:
            active.append(name)
            # References in fallback branches can also create a cycle.
            for dependency in VARIABLE_NAME.finditer(value):
                resolve(dependency[1])
            result = None if name in cyclic else expand_variables(value, resolve, work)
            active.pop()
        resolved[name] = result
        return result

    for name in declared:
        resolve(name)
    work.charge(len(inherited) + len(resolved))
    return inherited | resolved
