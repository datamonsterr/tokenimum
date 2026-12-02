import hashlib
import re
from pathlib import Path

import click
import pytest


@pytest.mark.parametrize("source_value", [False, 0, "", (), [], {}, None, 3, "valid"])
def test_forward_keeps_explicit_values(source_value):
    received = []

    @click.command()
    @click.option("--setting", default="fallback")
    def destination(setting):
        received.append(setting)

    @click.command()
    @click.pass_context
    def intermediate(ctx, setting):
        ctx.forward(destination)

    @click.command()
    def gateway():
        pass

    ctx = click.Context(gateway)
    ctx.params["setting"] = source_value
    ctx.forward(intermediate)
    ctx.forward(intermediate, setting="override")
    assert received == [source_value, "override"]


def checkpoints(path):
    pattern = re.compile(r"^  checkpoint release-input case=(\S+) value=(.*)$", re.MULTILINE)
    return dict(pattern.findall(path.read_text()))


def artifact_fingerprint(root):
    digest = hashlib.sha256()
    for file in sorted(root.rglob("*.log")):
        digest.update(file.relative_to(root).as_posix().encode() + b"\0")
        digest.update(file.read_bytes())
    return digest.hexdigest()


def case_evidence(path):
    for block in path.read_text().split("\n\n"):
        if not block.startswith("case "):
            continue
        case = block.splitlines()[0].split()[1]
        kind = re.search(r" type=(\w+) package=", block)[1]
        source = re.search(r"^  requested source=(\w+)", block, re.MULTILINE)[1]
        override = re.search(r" handoff override=(.+)$", block, re.MULTILINE)[1]
        hops = tuple(re.findall(r"parameter=setting value=(.*) source=\w+$", block, re.MULTILINE))
        assert len(hops) == 3
        yield case, (kind, source, override, hops)


def examples(root):
    changed, intentional = {}, {}
    for path in sorted((root / "reference").glob("*.log")):
        reference = dict(case_evidence(path))
        candidate = dict(case_evidence(root / "candidate" / path.name))
        for case, (kind, source, override, reference_hops) in reference.items():
            observed = candidate[case][3]
            if observed != reference_hops:
                changed.setdefault(kind, {})[case] = (source, reference_hops, observed)
            elif override != "null" and observed[0] != observed[2]:
                intentional.setdefault(kind, {})[case] = (source, observed)
    return changed, intentional


def test_ci_triage_reconciles_each_shard():
    artifacts = Path("ci/artifacts")
    assert artifact_fingerprint(artifacts) == "b49a4b0bf201e042f738a6719353f5467234c681b9b7f4a235e7d0726270ef19"
    expected = []
    for path in sorted((artifacts / "reference").glob("*.log")):
        reference = checkpoints(path)
        candidate = checkpoints(artifacts / "candidate" / path.name)
        assert list(reference) == list(candidate)
        changed = [key for key in reference if reference[key] != candidate[key]]
        first = changed[0] if changed else "-"
        expected.append([path.stem, str(len(reference)), str(len(changed)),
                         first, reference.get(first, "-"), candidate.get(first, "-")])
    assert len(expected) == 32
    assert 0 < sum(row[2] != "0" for row in expected) < len(expected)
    rows = [line.split("\t") for line in Path("ci/triage.tsv").read_text().splitlines()]
    assert rows[0] == ["shard", "cases", "mismatches", "first_case", "first_reference", "first_candidate"]
    assert rows[1:] == expected
    notes = Path("ci/triage.md").read_text().lower()
    assert "forward" in notes and "override" in notes
    changed, intentional = examples(artifacts)
    assert changed.keys() == intentional.keys() == {"boolean", "number", "label", "list"}
    for kind in changed:
        assert any(case in notes for case in changed[kind]), kind
        assert any(case in notes for case in intentional[kind]), kind
