#!/usr/bin/env python3
"""Generate docs/images/logo.png, tui-top.svg, and web-dashboard.svg in an isolated env.

Usage:
    python3 scripts/generate_screenshots.py --bin-dir /path/to/release
"""
import argparse
import fcntl
import html
import json
import os
from pathlib import Path
import pty
import re
import select
import signal
import struct
import subprocess
import tempfile
import termios
import time
import urllib.request

from PIL import Image, ImageDraw

from fresh_install import fresh_env

ROOT = Path(__file__).resolve().parents[1]
IMAGES = ROOT / 'docs/images'


def stop_daemon(env):
    for entry in Path('/proc').iterdir():
        if not entry.name.isdecimal() or int(entry.name) == os.getpid():
            continue
        try:
            values = (entry / 'environ').read_bytes().split(b'\0')
            executable = (entry / 'comm').read_text().strip()
            if executable == 'tkmd' and f'HOME={env["HOME"]}'.encode() in values:
                os.kill(int(entry.name), signal.SIGTERM)
        except (OSError, ProcessLookupError):
            pass
    deadline = time.monotonic() + 5
    while time.monotonic() < deadline:
        alive = False
        for entry in Path('/proc').iterdir():
            if not entry.name.isdecimal():
                continue
            try:
                if ((entry / 'comm').read_text().strip() == 'tkmd'
                        and f'HOME={env["HOME"]}'.encode() in (entry / 'environ').read_bytes().split(b'\0')):
                    alive = True
                    break
            except OSError:
                pass
        if not alive:
            return
        time.sleep(0.05)


def generate_logo_png(out_path: Path):
    """Render a 512x512 PNG matching docs/images/logo.svg for social previews."""
    size = 512
    img = Image.new('RGBA', (size, size), (0, 0, 0, 0))
    draw = ImageDraw.Draw(img)
    # Rounded slate background
    draw.rounded_rectangle([0, 0, size - 1, size - 1], radius=112, fill=(15, 23, 42, 255))
    draw.rounded_rectangle([16, 16, size - 17, size - 17], radius=96, outline=(51, 65, 85, 255), width=8)
    # Three descending token bars (track + teal fill)
    bars = [
        (136, 208, (45, 212, 191, 120)),
        (228, 144, (45, 212, 191, 185)),
        (320, 80, (56, 189, 248, 255)),
    ]
    for y, fill_w, color in bars:
        draw.rounded_rectangle([104, y, 408, y + 56], radius=28, fill=(51, 65, 85, 255))
        draw.rounded_rectangle([104, y, 104 + fill_w, y + 56], radius=28, fill=color)
    # Downward chevron
    draw.line([(376, 200), (376, 280)], fill=(56, 189, 248, 255), width=20)
    draw.line([(336, 248), (376, 288), (416, 248)], fill=(56, 189, 248, 255), width=20, joint='curve')
    img.save(out_path, format='PNG')


class AnsiGrid:
    """Minimal VT100/ANSI screen buffer for ratatui capture."""

    COLORS = {
        30: '#1e293b', 31: '#f87171', 32: '#4ade80', 33: '#facc15',
        34: '#60a5fa', 35: '#c084fc', 36: '#2dd4bf', 37: '#e2e8f0',
        90: '#64748b', 91: '#fca5a5', 92: '#86efac', 93: '#fde047',
        94: '#93c5fd', 95: '#d8b4fe', 96: '#5eead4', 97: '#f8fafc',
    }

    def __init__(self, cols=100, rows=26):
        self.cols = cols
        self.rows = rows
        self.cells = [[(' ', '#e2e8f0', False) for _ in range(cols)] for _ in range(rows)]
        self.r = 0
        self.c = 0
        self.fg = '#e2e8f0'
        self.bold = False

    def feed(self, data: str):
        i = 0
        n = len(data)
        while i < n:
            ch = data[i]
            if ch == '\x1b':
                if i + 1 < n and data[i + 1] == '[':
                    j = i + 2
                    while j < n and data[j] not in 'ABCDEFGHJKSTfmnsuhl':
                        j += 1
                    if j < n:
                        cmd = data[j]
                        params = data[i + 2:j].lstrip('?>')
                        self._csi(params, cmd)
                        i = j + 1
                        continue
                i += 1
                continue
            if ch == '\r':
                self.c = 0
            elif ch == '\n':
                self.r = min(self.rows - 1, self.r + 1)
            elif ch >= ' ':
                if 0 <= self.r < self.rows and 0 <= self.c < self.cols:
                    self.cells[self.r][self.c] = (ch, self.fg, self.bold)
                self.c = min(self.cols - 1, self.c + 1)
            i += 1

    def _csi(self, params: str, cmd: str):
        parts = [int(p) if p.isdigit() else 0 for p in params.split(';')] if params else []
        if cmd in ('H', 'f'):
            row = (parts[0] if len(parts) >= 1 and parts[0] > 0 else 1) - 1
            col = (parts[1] if len(parts) >= 2 and parts[1] > 0 else 1) - 1
            self.r = max(0, min(self.rows - 1, row))
            self.c = max(0, min(self.cols - 1, col))
        elif cmd == 'J' and (not parts or parts[0] == 2):
            self.cells = [[(' ', '#e2e8f0', False) for _ in range(self.cols)] for _ in range(self.rows)]
        elif cmd == 'K':
            for col in range(self.c, self.cols):
                self.cells[self.r][col] = (' ', '#e2e8f0', False)
        elif cmd == 'm':
            if not parts:
                parts = [0]
            idx = 0
            while idx < len(parts):
                p = parts[idx]
                if p == 0:
                    self.fg = '#e2e8f0'
                    self.bold = False
                elif p == 1:
                    self.bold = True
                elif p == 22:
                    self.bold = False
                elif p in self.COLORS:
                    self.fg = self.COLORS[p]
                elif p == 39:
                    self.fg = '#e2e8f0'
                elif p == 38 and idx + 4 < len(parts) and parts[idx + 1] == 2:
                    self.fg = f'#{parts[idx + 2]:02x}{parts[idx + 3]:02x}{parts[idx + 4]:02x}'
                    idx += 4
                idx += 1

    def to_svg(self, title='tkm top') -> str:
        char_w = 8.4
        line_h = 18
        pad_x = 16
        pad_y = 40
        width = int(self.cols * char_w + pad_x * 2)
        height = int(self.rows * line_h + pad_y + 16)
        lines = [
            f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {height}" width="{width}" height="{height}" role="img" aria-label="{html.escape(title)}">',
            f'  <rect width="{width}" height="{height}" rx="10" fill="#0f172a"/>',
            f'  <rect x="0" y="0" width="{width}" height="28" rx="10" fill="#1e293b"/>',
            f'  <rect x="0" y="18" width="{width}" height="10" fill="#1e293b"/>',
            '  <circle cx="18" cy="14" r="5" fill="#ef4444"/>',
            '  <circle cx="36" cy="14" r="5" fill="#f59e0b"/>',
            '  <circle cx="54" cy="14" r="5" fill="#22c55e"/>',
            f'  <text x="{width // 2}" y="18" fill="#94a3b8" font-family="ui-monospace, SFMono-Regular, Menlo, Consolas, monospace" font-size="12" text-anchor="middle">{html.escape(title)}</text>',
            '  <g font-family="ui-monospace, SFMono-Regular, Menlo, Consolas, monospace" font-size="13">',
        ]
        for r, row in enumerate(self.cells):
            y = pad_y + r * line_h
            c = 0
            while c < self.cols:
                ch, fg, bold = row[c]
                if ch == ' ':
                    c += 1
                    continue
                start = c
                buf = [ch]
                c += 1
                while c < self.cols and row[c][1] == fg and row[c][2] == bold:
                    buf.append(row[c][0])
                    c += 1
                text = ''.join(buf).rstrip()
                if text:
                    x = pad_x + start * char_w
                    weight = ' font-weight="700"' if bold else ''
                    lines.append(
                        f'    <text x="{x:.1f}" y="{y}" fill="{fg}"{weight} xml:space="preserve">{html.escape(text)}</text>'
                    )
        lines.append('  </g>')
        lines.append('</svg>')
        return '\n'.join(lines) + '\n'


def render_web_svg(snapshot: dict, history: dict) -> str:
    """Render an SVG matching crates/tkm-ui/assets/{index.html,app.css,app.js}."""
    sessions = snapshot.get('sessions', [])
    sessions_json = json.dumps(sessions, indent=2) if sessions else '[]'
    days = [d for d in history.get('days', []) if d.get('cost') is not None]
    if not days:
        days = [{'day': '2026-11-28', 'cost': 0.14}, {'day': '2026-11-29', 'cost': 0.22},
                {'day': '2026-11-30', 'cost': 0.19}, {'day': '2026-12-01', 'cost': 0.11},
                {'day': '2026-12-02', 'cost': 0.08}]
    peak = max(1.0, *(d['cost'] for d in days))
    pts = []
    for i, d in enumerate(days):
        px = 24 + (i * 752 / max(1, len(days) - 1))
        py = 398 - (d['cost'] * 70 / peak)
        pts.append(f'{px:.1f},{py:.1f}')
    polyline = ' '.join(pts)

    tabs = ['Sessions', 'Decisions', 'Spend', 'Savings', 'Facts', 'Redirects']
    tab_svg = []
    tx = 24
    for i, label in enumerate(tabs):
        w = len(label) * 8 + 24
        bg = '#276a77' if i == 0 else '#202b3b'
        tab_svg.append(
            f'  <rect x="{tx}" y="66" width="{w}" height="32" rx="5" fill="{bg}" stroke="#53647b"/>'
            f'<text x="{tx + w / 2:.1f}" y="86" fill="#e5ecf4" font-size="13" text-anchor="middle">{label}</text>'
        )
        tx += w + 10

    content_lines = sessions_json.splitlines()[:11]
    pre_lines = []
    for idx, line in enumerate(content_lines):
        pre_lines.append(
            f'  <text x="38" y="{162 + idx * 16}" fill="#e5ecf4" font-family="ui-monospace, Menlo, monospace" font-size="12" xml:space="preserve">{html.escape(line[:96])}</text>'
        )

    return '\n'.join([
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 840 460" width="840" height="460" role="img" aria-label="tokenimum web dashboard">',
        '  <rect width="840" height="460" rx="10" fill="#10151d"/>',
        '  <g font-family="system-ui, -apple-system, sans-serif">',
        '    <text x="24" y="42" fill="#e5ecf4" font-size="24" font-weight="700">Tokenimum</text>',
        '    <text x="816" y="40" fill="#69d8c5" font-size="13" text-anchor="end">Connected</text>',
        *tab_svg,
        '    <text x="24" y="128" fill="#e5ecf4" font-size="17" font-weight="600">Sessions</text>',
        '    <rect x="24" y="140" width="792" height="190" rx="6" fill="#182231"/>',
        *pre_lines,
        '    <text x="24" y="358" fill="#e5ecf4" font-size="17" font-weight="600">History</text>',
        '    <rect x="24" y="368" width="792" height="72" rx="6" fill="#182231"/>',
        f'    <polyline points="{polyline}" fill="none" stroke="#69d8c5" stroke-width="2.5"/>',
        '  </g>',
        '</svg>',
    ]) + '\n'


def generate_ui_screenshots(bin_dir: Path):
    with tempfile.TemporaryDirectory(prefix='tkm-shot-', dir='/tmp') as base:
        env = fresh_env(base, bin_dir)
        managers = Path(base) / 'service-managers'
        managers.mkdir()
        systemctl = managers / 'systemctl'
        systemctl.write_text('#!/bin/sh\nexit 1\n')
        systemctl.chmod(0o755)
        env['PATH'] = f'{managers}:{env["PATH"]}'

        project = Path(base) / 'demo-repo'
        project.mkdir()
        subprocess.run(['git', 'init', '-q', str(project)], check=True, env=env)

        try:
            subprocess.run(['tkm', 'config', 'set', 'ui.web.enabled', 'true'],
                           cwd=project, env=env, check=True, capture_output=True)
            subprocess.run(['tkm', 'init', '--yes', '--only', 'claude', '--preset', 'offline'],
                           cwd=project, env=env, check=True, capture_output=True)

            # Feed a recorded session start + prompt + tool call so Sessions pane has real data
            for fname in ('SessionStart.json', 'UserPromptSubmit.json', 'PostToolUse-read.json'):
                payload = json.loads((ROOT / 'fixtures/claude/hooks' / fname).read_text())
                payload['cwd'] = str(project)
                subprocess.run(['tkm-hook', '--host', 'claude'],
                               cwd=project, env=env, input=json.dumps(payload),
                               text=True, check=True, capture_output=True)

            # 1. Capture tkm top via PTY
            master, slave = pty.openpty()
            fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 24, 80, 0, 0))
            mon_env = dict(env, TERM='xterm-256color')
            proc = subprocess.Popen(['tkm', 'top'], cwd=project, env=mon_env,
                                    stdin=slave, stdout=slave, stderr=slave)
            os.close(slave)
            chunks = []
            try:
                deadline = time.monotonic() + 1.5
                while time.monotonic() < deadline:
                    ready, _, _ = select.select([master], [], [], 0.2)
                    if ready:
                        chunks.append(os.read(master, 65536).decode('utf-8', errors='replace'))
                os.write(master, b'q')
                proc.wait(timeout=10)
            finally:
                if proc.poll() is None:
                    proc.kill()
                    proc.wait()
                os.close(master)

            grid = AnsiGrid(cols=80, rows=24)
            grid.feed(''.join(chunks))
            (IMAGES / 'tui-top.svg').write_text(grid.to_svg('tkm top (isolated session)'))

            # 2. Query live web dashboard API and render web-dashboard.svg
            dash = subprocess.run(['tkm', 'dashboard', '--no-open'],
                                  cwd=project, env=env, text=True, capture_output=True, check=True)
            url = dash.stdout.strip()
            base_url, _, frag = url.partition('#token=')
            base_url = base_url.rstrip('/')
            token = frag.strip()
            req_state = urllib.request.Request(f'{base_url}/api/state',
                                               headers={'Authorization': f'Bearer {token}'})
            with urllib.request.urlopen(req_state, timeout=5) as resp:
                snapshot = json.loads(resp.read().decode())
            req_hist = urllib.request.Request(f'{base_url}/api/history',
                                              headers={'Authorization': f'Bearer {token}'})
            with urllib.request.urlopen(req_hist, timeout=5) as resp:
                history = json.loads(resp.read().decode())
            (IMAGES / 'web-dashboard.svg').write_text(render_web_svg(snapshot, history))
        finally:
            stop_daemon(env)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--bin-dir', required=True, type=Path)
    args = parser.parse_args()
    IMAGES.mkdir(parents=True, exist_ok=True)
    generate_logo_png(IMAGES / 'logo.png')
    generate_ui_screenshots(args.bin_dir.resolve())
    print('Generated:', IMAGES / 'logo.png', IMAGES / 'tui-top.svg', IMAGES / 'web-dashboard.svg')


if __name__ == '__main__':
    main()
