import re
import runpy
from pathlib import Path

import pytest
from jinja2 import ChoiceLoader, DictLoader, Environment, PrefixLoader, TemplateNotFound


def test_choice_order_and_fallback():
    early = PrefixLoader({"acme": DictLoader({"banner": "local {{ name }}"}), "shared": DictLoader({"help": "help"})})
    late = PrefixLoader({"acme": DictLoader({"banner": "shared", "policy": "common"})})
    env = Environment(loader=ChoiceLoader([early, late]))
    assert env.get_template("acme/banner").render(name="Ada") == "local Ada"
    assert env.get_template("acme/policy").render() == "common"
    assert env.get_template("shared/help").render() == "help"
    with pytest.raises(TemplateNotFound, match="acme/missing"):
        env.get_template("acme/missing")


def test_dict_loader_reports_edit_and_removal():
    mapping = {"note": "draft"}
    loader = DictLoader(mapping)
    env = Environment(loader=loader, auto_reload=True)
    first = env.get_template("note")
    assert first.render() == "draft"
    mapping["note"] = "approved"
    assert not first.is_up_to_date
    current = env.get_template("note")
    assert current.render() == "approved"
    del mapping["note"]
    assert not current.is_up_to_date
    with pytest.raises(TemplateNotFound):
        env.get_template("note")


def test_cached_lookup_updates_only_template_globals():
    env = Environment(loader=DictLoader({"a": "{{ audience }}:{{ edition }}", "b": "{{ audience }}"}),
                      cache_size=10)
    env.globals["audience"] = "public"
    first = env.get_template("a", globals={"edition": 1, "audience": "staff"})
    assert first.render() == "staff:1"
    second = env.get_template("a", globals={"edition": 2})
    assert second is first and second.render() == "staff:2"
    assert env.get_template("a").render() == "staff:2"
    assert env.get_template("b").render() == "public"


def test_replay_and_findings(monkeypatch, tmp_path):
    replay = runpy.run_path("incident/replay.py")
    findings = Path("incident/findings.md").read_text()
    monkeypatch.chdir(tmp_path)
    for stage in replay["STAGES"]:
        assert replay["run"](stage) == 0
        section = findings.split(f"## {stage}\n", 1)[1].split("\n## ", 1)[0]
        for tenant, (subject, venue, _) in replay["TENANTS"].items():
            line = next(line for line in section.splitlines() if line.startswith(f"| {tenant} |"))
            changed_cases = [case for case in replay["BULLETINS"] if replay["case_changes"](tenant, case, stage)]
            sample = next(case for case in changed_cases if f"`{case}`" in line)
            expected = replay["reference"](tenant, sample, stage)
            heading = re.search(r"<h1>(.*?)</h1>", expected)[1]
            recipient = re.search(r"Recipient: (.*?)\.", expected)[1]
            assert f"{len(changed_cases)}/{len(replay['BULLETINS'])}" in line
            assert heading in line and recipient in line and venue in line
            before = {"initial": "Shared bulletin", "edit": f"{subject} — local 1", "warm": "Guests"}[stage]
            assert before in line
