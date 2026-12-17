"""A widget Blueprint's layout, readable: its widget tree as the designer left it, each widget with
its class, its slot's settings (anchors, offsets, padding, alignment...) and the properties that
differ from its class's defaults, then the Blueprint's own default values. Read from the mod kit's
assets through UAssetGUI like `blueprint.py`, e.g. `WBP_BrickEditor`: where each bar sits.
"""

from __future__ import annotations

from .blueprint import Decompiler

# The parent's link to a child, shown by the tree itself.
LINKS = {"Slot", "Slots", "Content", "Parent"}
# Only used by the editor's designer.
DESIGNER = {"bExpandedInDesigner", "DisplayLabel", "CategoryName", "bIsVariable"}


class Layout:
    def __init__(self, asset: dict):
        self.exports = asset["Exports"]
        self.names = Decompiler(asset)

    def lines(self) -> list[str]:
        out = []
        for export in self.exports:
            # An asset holds the tree twice: the editor's, and the compiled class's (`..._C`).
            owner = self.names.object_name(export.get("OuterIndex"))
            if export["ObjectName"].startswith("WidgetTree") and owner.endswith("_C"):
                root = value_of(export, "RootWidget")
                out.append(f"== {owner}")
                out += self.widget(root, None, 1) if root else ["  (no widgets of its own)"]
        for export in self.exports:
            if export["ObjectName"].startswith("Default__"):
                out.append(f"== {export['ObjectName']}")
                out += [f"  {name} = {self.show(p)}" for name, p in properties(export)]
        return out

    def widget(self, index: int, slot: dict | None, depth: int) -> list[str]:
        indent = "  " * depth
        if index < 0:
            return [f"{indent}{self.names.object_name(index)} (imported)"]
        export = self.exports[index - 1]
        kind = self.names.object_name(export["ClassIndex"]).split(".")[-1]
        out = [f"{indent}{export['ObjectName']}: {kind}"]
        if slot:
            settings = self.settings(slot)
            if settings:
                out.append(f"{indent}    [slot] {settings}")
        settings = self.settings(export)
        if settings:
            out.append(f"{indent}    {settings}")
        for child in value_of(export, "Slots") or []:
            child_slot = self.exports[child["Value"] - 1]
            content = value_of(child_slot, "Content")
            if content:
                out += self.widget(content, child_slot, depth + 1)
        return out

    def settings(self, export: dict) -> str:
        return ", ".join(
            f"{name}={self.show(p)}"
            for name, p in properties(export)
            if name not in LINKS and name not in DESIGNER
        )

    def show(self, p: object) -> str:
        """A property's value (or a plain value), shortened."""
        if isinstance(p, dict):
            kind = p.get("$type", "").split(",")[0].split(".")[-1]
            if kind == "ObjectPropertyData":
                return self.names.object_name(p["Value"])
            if kind == "SoftObjectPropertyData":
                path = ((p["Value"] or {}).get("AssetPath") or {}).get("AssetName")
                return f"soft({path})"
            if kind == "TextPropertyData":
                return repr(p.get("CultureInvariantString") or p.get("Value"))
            if kind == "EnumPropertyData" or kind == "BytePropertyData":
                return str(p.get("Value") if p.get("Value") is not None else p.get("EnumValue")).split("::")[-1]
            if "Value" in p:
                return self.show(p["Value"])
            return "{" + ", ".join(f"{k}: {self.show(v)}" for k, v in p.items() if k != "$type") + "}"
        if isinstance(p, list):
            if all(isinstance(v, dict) and "Name" in v for v in p):
                named = [(v["Name"], self.show(v)) for v in p]
                # Structs like vectors hold one value named after the property.
                if len(named) == 1:
                    return named[0][1]
                return "{" + ", ".join(f"{name}: {value}" for name, value in named) + "}"
            return "[" + ", ".join(map(self.show, p)) + "]"
        if isinstance(p, float):
            return f"{p:g}"
        return str(p)


def properties(export: dict) -> list[tuple[str, dict]]:
    return [(p["Name"], p) for p in export.get("Data") or []]


def value_of(export: dict, name: str):
    return next((p["Value"] for n, p in properties(export) if n == name), None)
