import asyncio
import copy
import io
import os

import pytest

from jinja2 import DictLoader, Environment, FileSystemBytecodeCache
from jinja2 import TemplateNotFound, TemplateSyntaxError, UndefinedError, pass_context
from jinja2 import bccache
from jinja2.ext import babel_extract
from jinja2.nativetypes import NativeEnvironment
from jinja2.utils import missing


def test_read_incoming_value_before_branch_reassigns_it():
    template = Environment().from_string(
        "{% if true %}{{ card.title }}{% set card = 'featured' %}"
        "{% elif false %}{% set card = 'urgent' %}"
        "{% else %}{% set card = 'standard' %}{% endif %}|{{ card }}"
    )
    assert template.render(card={"title": "News"}) == "News|featured"


def test_filter_can_call_a_render_aware_predicate():
    @pass_context
    def permitted(context, item):
        return item in context["visible"]

    env = Environment()
    env.tests["permitted"] = permitted
    template = env.from_string("{{ items | select('permitted') | join(',') }}")
    assert template.render(items=["ops", "sales"], visible={"sales"}) == "sales"


def test_federated_profile_is_not_a_mail_link():
    template = Environment().from_string("{{ text | urlize }}")
    assert template.render(text="Find @station@social.example") == (
        "Find @station@social.example"
    )


def test_overlay_can_await_parent_environment_functions():
    async def label():
        return "ready"

    async def render():
        env = Environment(enable_async=True)
        overlay = env.overlay(autoescape=True)
        return await overlay.from_string("{{ label() }}").render_async(label=label)

    assert asyncio.run(render()) == "ready"


def test_literal_braces_in_template_name_do_not_mask_missing_macro():
    env = Environment(
        loader=DictLoader(
            {
                "mail/{audience}.txt": "{% from 'shared.txt' import banner %}{{ banner() }}",
                "shared.txt": "{% macro footer() %}Thanks{% endmacro %}",
            }
        )
    )
    with pytest.raises(UndefinedError):
        env.get_template("mail/{audience}.txt").render()


def test_native_block_call_preserves_numeric_value():
    template = NativeEnvironment().from_string(
        "{% block limit %}{{ 37 }}{% endblock %}"
        "{{ self.limit() + 5 }}"
    )
    assert template.render() == 3742


def test_required_parent_section_rejects_a_nested_statement():
    with pytest.raises(TemplateSyntaxError):
        Environment().from_string(
            "{% block banner required %}{% if enabled %}{% endif %}{% endblock %}"
        )


def test_copying_absence_marker_keeps_its_identity():
    assert copy.deepcopy({"deferred": [missing]})["deferred"][0] is missing


def test_cache_entry_removed_at_open_is_a_miss(tmp_path, monkeypatch):
    cache = FileSystemBytecodeCache(str(tmp_path))
    env = Environment(loader=DictLoader({"card": "Ready"}), bytecode_cache=cache, cache_size=0)
    assert env.get_template("card").render() == "Ready"
    real_open = open

    def race_open(filename, mode):
        if mode == "rb":
            os.unlink(filename)
        return real_open(filename, mode)

    monkeypatch.setattr(bccache, "open", race_open, raising=False)
    assert env.get_template("card").render() == "Ready"


def test_deleted_mapping_entry_is_not_served_from_template_cache():
    templates = {"receipt": "paid"}
    env = Environment(loader=DictLoader(templates), auto_reload=True)
    assert env.get_template("receipt").render() == "paid"
    del templates["receipt"]
    with pytest.raises(TemplateNotFound):
        env.get_template("receipt")


def test_render_keeps_requested_line_ending_on_final_line():
    env = Environment(newline_sequence="\r\n", keep_trailing_newline=True)
    assert env.from_string("OK\n").render() == "OK\r\n"


def test_extract_reads_a_legacy_encoded_translation_catalog():
    source = io.BytesIO("{{ gettext('déjà prêt') }}".encode("cp1252"))
    assert list(babel_extract(source, ("gettext",), (), {"encoding": "cp1252"})) == [
        (1, "gettext", "déjà prêt", [])
    ]
