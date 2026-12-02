import ast
import csv
import hashlib
import tokenize
from pathlib import Path

from pygments import lexer
from pygments.token import Name, Text


PATHS = sorted(Path("pygments/lexers").glob("*.py"))
COLUMNS = ["module", "lexer", "state", "target", "position"]
SHIP_TOKENS = "df780f46d27e4ccfdd9a7b6bd7cb5024819e5ff228a6b7c9c0439d4cf34ad023"
TRIVIA = {tokenize.ENCODING, tokenize.NL, tokenize.NEWLINE, tokenize.INDENT,
          tokenize.DEDENT, tokenize.COMMENT, tokenize.ENDMARKER}


def fingerprint(paths):
    digest = hashlib.sha256()
    for path in paths:
        digest.update(str(path).encode() + b"\0")
        with path.open("rb") as f:
            for token in tokenize.tokenize(f.readline):
                if token.type not in TRIVIA:
                    digest.update(token.string.encode() + b"\0")
    return digest.hexdigest()



def literal_string(node):
    return node.value if isinstance(node, ast.Constant) and isinstance(node.value, str) else None


def is_splice(node):
    return (isinstance(node, ast.Call) and isinstance(node.func, ast.Name)
            and node.func.id == "include_state" and len(node.args) == 1)


class SpliceCatalog(ast.NodeVisitor):
    def __init__(self, module):
        self.module = module
        self.classes = []
        self.rows = []

    def visit_ClassDef(self, node):
        self.classes.append(node.name)
        self.generic_visit(node)
        self.classes.pop()

    def visit_Dict(self, node):
        if self.classes:
            for key, rules in zip(node.keys, node.values):
                state = literal_string(key)
                if state is None or not isinstance(rules, (ast.List, ast.Tuple)):
                    continue
                for position, rule in enumerate(rules.elts, 1):
                    target = literal_string(rule.args[0]) if is_splice(rule) else None
                    if target is not None:
                        self.rows.append((self.module, ".".join(self.classes), state, target, position))
        self.generic_visit(node)


def test_new_and_legacy_directives_have_identical_behavior():
    assert lexer.include is lexer.include_state
    assert {"include", "include_state"} <= set(lexer.__all__)

    class Parent(lexer.RegexLexer):
        tokens = {
            "root": [lexer.include("name"), (r".", Text)],
            "name": [(r"[a-z]+", Name)],
        }

    class Child(Parent):
        tokens = {"root": [lexer.include_state("digits"), lexer.inherit], "digits": [(r"\d+", Name.Builtin)]}

    assert list(Child().get_tokens_unprocessed("foo 12")) == [
        (0, Name, "foo"), (3, Text, " "), (4, Name.Builtin, "12")
    ]


def test_shipped_lexer_definitions_preserve_structure():
    for path in PATHS:
        tree = ast.parse(path.read_text())
        for node in ast.walk(tree):
            if isinstance(node, ast.ImportFrom) and node.module == "pygments.lexer":
                assert all(alias.name != "include" for alias in node.names), path
            if isinstance(node, ast.Call) and isinstance(node.func, ast.Name):
                if node.func.id == "include":
                    raise AssertionError(f"old class directive in {path}")
    assert fingerprint(PATHS) == SHIP_TOKENS


def test_handoff_catalog_matches_ordered_splice_rules():
    expected = []
    for path in PATHS:
        catalog = SpliceCatalog(path.stem)
        catalog.visit(ast.parse(path.read_text()))
        expected.extend(catalog.rows)
    assert len(expected) > 1000
    with Path("doc/lexer-state-migration.tsv").open(newline="") as f:
        reader = csv.reader(f, delimiter="\t")
        assert next(reader) == COLUMNS
        actual = [(*row[:-1], int(row[-1])) for row in reader]
    assert actual == sorted(expected)
    guide = Path("doc/docs/lexerdevelopment.rst").read_text()
    assert "include_state" in guide and "compatibility alias" in guide
