"""Translate a power plan match into a Home Assistant select state."""

from collections import Counter
from dataclasses import dataclass

PRESET_TITLES = {2: "economy", 3: "performance", 4: "balanced"}
MANUAL = "manual"


def _labels(rows: object) -> dict[str, str]:
    labels = {}
    for row in rows if isinstance(rows, list) else ():
        if not isinstance(row, dict):
            continue
        identifier, name, caption = row.get("id"), row.get("name"), row.get("default_title")
        if isinstance(identifier, str) and 0 < len(identifier) <= 129 and isinstance(name, str):
            title = PRESET_TITLES.get(caption) if type(caption) is int else None
            labels[identifier] = title or name or identifier
    counts = Counter(labels.values())
    return {
        key: f"{label} ({key})" if counts[label] > 1 or label == MANUAL else label
        for key, label in labels.items()
    }


@dataclass(frozen=True)
class PresetSelection:
    """Manual is a description of a mixed state, never a command."""

    labels: dict[str, str]
    current: str | None

    @classmethod
    def from_snapshot(cls, snapshot):
        if snapshot is None or "preset" not in snapshot.data:
            return cls({}, None)
        labels = _labels(snapshot.capabilities.get("presets"))
        selected = snapshot.data["preset"]
        if selected is None and labels:
            return cls(labels, MANUAL)
        return cls(labels, labels.get(selected) if isinstance(selected, str) else None)

    @property
    def options(self) -> list[str]:
        values = list(self.labels.values())
        if self.current == MANUAL:
            values.append(MANUAL)
        return values

    def command_id(self, option: str) -> str | None:
        return next((key for key, label in self.labels.items() if label == option), None)
