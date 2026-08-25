# tokenmon-rs

Rust port of [token-monitor](https://github.com/Javis603/token-monitor): read
each host's AI-tool token usage via
[tokscale-core](https://github.com/Javis603/tokscale), write one JSON record
per host, aggregate a shared directory, and show a multi-host TUI.

Status: **M1 (collection loop)** — see [PLAN.md](PLAN.md) for the milestone plan.

## Usage

```text
tokenmon collect --once [--clients a,b] [--since YYYY-MM-DD]
tokenmon tui [--interval SECS]        # q quit · r refresh · auto-scan every 60s
```

`collect --once` writes `devices/<deviceId>.json` under `%APPDATA%\tokenmon\`
(Windows) or `~/.config/tokenmon/` (elsewhere); the TUI reuses the same
collection path and rewrites the file on every tick.

Environment:

- `TOKENMON_ALL_TIME_SINCE` — all-time window epoch (default `2024-01-01`)
- `TOKENMON_NETDISK_DIR` — optional netdisk mirror directory (M4)

## Semantics notes

- Token totals come from tokscale-core's authoritative `DailyTotals.tokens`,
  which includes reasoning tokens. The `input`/`output`/`cacheRead`/
  `cacheWrite` components are informational and do not sum to `totalTokens`
  on clients that report reasoning as a disjoint bucket.
- M1 reconciliation: `collect --once` totals match
  `tokscale --json --today/--month/--since` exactly (verified back-to-back).
