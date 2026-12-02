import importlib.metadata
import io
import pdb
import pickle
import sys
from datetime import datetime

import click
from click.testing import CliRunner


def test_nested_menu_summary_keeps_words_after_an_abbreviation():
    @click.group()
    def cli():
        pass

    @cli.command(help="Compare prices vs. inventory. Reports are optional.")
    def compare():
        pass

    result = CliRunner().invoke(cli, ["--help"])
    assert result.exit_code == 0
    row = next(line for line in result.stdout.splitlines() if line.strip().startswith("compare "))
    assert row.rstrip().endswith("Compare prices vs. inventory.")


def test_deserialized_option_without_a_default_is_usable():
    option = click.Option(["--label"])
    duplicate = pickle.loads(pickle.dumps(option))
    seen = []
    command = click.Command("record", params=[duplicate], callback=lambda label: seen.append(label))
    result = CliRunner().invoke(command, ["--label", "ready"])
    assert result.exit_code == 0
    assert seen == ["ready"]


def test_positional_parameter_does_not_collide_with_automatic_help():
    @click.command()
    @click.argument("help", type=click.INT)
    def cli(help):
        return help + 4

    result = CliRunner().invoke(cli, ["11"], standalone_mode=False)
    assert result.exit_code == 0
    assert result.return_value == 15


def test_usage_for_a_parameterless_command_is_not_blank():
    @click.command(add_help_option=False, options_metavar="")
    def inspect():
        pass

    result = CliRunner().invoke(inspect, ["--bogus"], prog_name="ledger-inspect")
    assert result.exit_code == 2
    assert result.stderr.splitlines()[0].rstrip().endswith("ledger-inspect")


def test_usage_error_points_at_the_help_switch_that_is_still_available():
    @click.command(context_settings={"help_option_names": ["--manual", "-?"]})
    @click.option("--manual", "manual_file")
    def cli(manual_file):
        pass

    runner = CliRunner()
    result = runner.invoke(cli, ["--bogus"], prog_name="ledger-export")
    assert result.exit_code == 2
    assert "ledger-export -?" in result.stderr
    assert runner.invoke(cli, ["-?"]).exit_code == 0


def test_zsh_completion_with_a_description_preserves_value_separator():
    from click.shell_completion import CompletionItem, ZshComplete

    @click.command()
    @click.argument("target", shell_complete=lambda *_: [
        CompletionItem("registry:blue", help="Blue worker pool"),
        CompletionItem("registry:green"),
    ])
    def cli(target):
        pass

    zsh = ZshComplete(cli, {}, "deploy", "_DEPLOY_COMPLETE")
    records = [zsh.format_completion(item).splitlines() for item in zsh.get_completions([], "registry:")]
    assert [row[1] for row in records] == [r"registry\:blue", "registry:green"]


def test_version_resolves_the_installed_distribution_for_an_import_name(monkeypatch):
    def version(name):
        if name == "ledger-tools-dist":
            return "4.7.1"
        raise importlib.metadata.PackageNotFoundError(name)

    monkeypatch.setattr(importlib.metadata, "version", version)
    monkeypatch.setattr(importlib.metadata, "packages_distributions", lambda: {
        "ledger_api": ["ledger-tools-dist"],
    })

    @click.command()
    @click.version_option(package_name="ledger_api", message="%(version)s")
    def cli():
        pass

    result = CliRunner().invoke(cli, ["--version"])
    assert (result.exit_code, result.stdout.strip()) == (0, "4.7.1")


def test_number_prompt_can_accept_a_zero_default_when_input_is_blank():
    @click.command()
    def cli():
        return click.prompt("Credits", default=0)

    result = CliRunner().invoke(cli, input="\n", standalone_mode=False)
    assert result.exit_code == 0
    assert result.return_value == 0


def test_fixed_width_pairs_keep_order_after_a_variadic_positional():
    @click.command()
    @click.argument("sources", nargs=-1)
    @click.argument("destination", nargs=2)
    def cli(sources, destination):
        return sources, destination

    result = CliRunner().invoke(
        cli, ["alpha", "beta", "eu", "archive"], standalone_mode=False
    )
    assert result.exit_code == 0
    assert result.return_value == (("alpha", "beta"), ("eu", "archive"))


def test_ambiguous_timestamp_uses_first_matching_caller_format():
    @click.command()
    @click.argument("date", type=click.DateTime(["%d / %m / %Y", "%m / %d / %Y"]))
    def cli(date):
        return date

    result = CliRunner().invoke(cli, ["04 / 09 / 2032"], standalone_mode=False)
    assert result.exit_code == 0
    assert result.return_value == datetime(2032, 9, 4)


def test_redirected_output_drops_external_terminal_color_sequences():
    output = io.StringIO()
    click.echo("\x1b[38:2::8:16:32mready\x1b[0m", file=output, color=False)
    assert output.getvalue() == "ready\n"


def test_debugger_inside_runner_reads_from_the_host_stream(monkeypatch):
    terminal_input = io.StringIO("host input")
    terminal_output = io.StringIO()
    monkeypatch.setattr(sys, "__stdin__", terminal_input)
    monkeypatch.setattr(sys, "__stdout__", terminal_output)

    @click.command()
    def cli():
        debugger = pdb.Pdb()
        debugger.stdout.write(debugger.stdin.read())
        click.echo("captured")

    result = CliRunner().invoke(cli, input="isolated input")
    assert result.exit_code == 0
    assert (terminal_output.getvalue(), result.stdout) == ("host input", "captured\n")
