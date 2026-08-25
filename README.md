# tokenmon-rs

Rust port of [token-monitor](https://github.com/Javis603/token-monitor): read
each host's AI-tool token usage via
[tokscale-core](https://github.com/Javis603/tokscale), write one JSON record
per host, aggregate a shared directory, and show a multi-host TUI.

Status: **M1 (collection loop)** — see [PLAN.md](PLAN.md) for the milestone plan.

## Usage

```text
tokenmon collect --once [--clients a,b] [--since YYYY-MM-DD]
tokenmon tui [--interval SECS]   # q quit · r refresh · tab view · 1/2/3 period
```

`collect --once` writes `devices/<deviceId>.json` under `%APPDATA%\tokenmon\`
(Windows) or `~/.config/tokenmon/` (elsewhere); the TUI reuses the same
collection path, rewrites the file on every tick, and aggregates every device
file in the folder into a fleet view. `Tab` cycles hosts / by-client /
by-model; `1`/`2`/`3` switch the today/month/allTime window. Hosts whose
today window has ended are excluded from the fleet totals and rendered
grayed out.

Environment:

- `TOKENMON_ALL_TIME_SINCE` — all-time window epoch (default `2024-01-01`)
- `TOKENMON_DATA_DIR` — override the devices directory (tests / shared folders)
- `TOKENMON_NETDISK_DIR` — optional netdisk mirror directory (M4)

## Semantics notes

- Token totals come from tokscale-core's authoritative `DailyTotals.tokens`,
  which includes reasoning tokens. The `input`/`output`/`cacheRead`/
  `cacheWrite` components are informational and do not sum to `totalTokens`
  on clients that report reasoning as a disjoint bucket.
- M1 reconciliation: `collect --once` totals match
  `tokscale --json --today/--month/--since` exactly (verified back-to-back).
