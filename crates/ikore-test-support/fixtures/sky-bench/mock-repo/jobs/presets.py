"""Build named-operand commands from regional desk presets."""
import json
import re
import tomllib
from pathlib import Path

def defaults(path):
    contents = Path(path).read_text(encoding="utf-8")
    extension = Path(path).suffix
    if extension == ".json":
        values = json.loads(contents)
    elif extension == ".toml":
        values = tomllib.loads(contents)
    elif extension == ".yaml":
        values = {}
        for line in contents.splitlines():
            matched = re.fullmatch(r"([a-z_]+): (\d+)", line)
            if not matched or matched[1] in values:
                raise ValueError("invalid desk preset")
            values[matched[1]] = int(matched[2])
    else:
        raise ValueError("unsupported preset format")
    if any(type(value) is not int or not re.fullmatch("[a-z_]+", key) for key, value in values.items()):
        raise ValueError("invalid preset operand")
    return values

def command(binding, rule, preset, overrides):
    inputs = defaults(preset)
    inputs.update(overrides)
    if any(type(value) is not int for value in inputs.values()):
        raise ValueError("expected whole units")
    pairs = " ".join(f"{key}={value}" for key,value in sorted(inputs.items()))
    return f"{binding}: {rule} {pairs}"
