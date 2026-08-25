# tokenmon-rs

Rust port of [token-monitor](https://github.com/Javis603/token-monitor): read
each host's AI-tool token usage via
[tokscale-core](https://github.com/Javis603/tokscale), write one JSON record
per host, aggregate a shared directory, and show a multi-host TUI.

Status: **M7 (desktop GUI)** — see [PLAN.md](PLAN.md) for the milestone plan.

## Usage

```text
tokenmon                  # no arguments: open the GUI (double-click friendly)
tokenmon gui [--interval SECS]   # egui desktop app
tokenmon tui [--interval SECS]   # q quit · r refresh · tab view · 1/2/3 period
tokenmon collect --once [--clients a,b] [--since YYYY-MM-DD]
tokenmon pricing          # show custom pricing config and merge state
```

Double-clicking the exe opens the desktop GUI (the console window stays open
for the CLI forms above; `q` quits the TUI). The TUI and the CLI stay fully
available.

## Desktop GUI

`tokenmon` (no arguments) or `tokenmon gui` opens an egui window: the fleet
summary on top (tokens and cost for today / month / allTime), a toolbar to
switch between the hosts / by-client / by-model tables and the three time
windows, and a status line with the last scan time, mirror failures, and the
countdown to the next scan.

Scans run on a background thread every 60 seconds by default
(`--interval SECS` to change), so a slow tokscale scan never freezes the
window; "立即扫描" forces a scan. The scan pipeline is identical to the TUI
and `collect --once`: one device record is written per tick (`%APPDATA%\tokenmon\devices\`
or `TOKENMON_DATA_DIR`), and the fleet aggregates the local data dir plus the
`TOKENMON_NETDISK_DIR` mirror. Custom pricing applies the same way, including
the restart-to-reload rule (the GUI loads pricing at process start).

## CLI / TUI

`collect --once` writes `devices/<deviceId>.json` under `%APPDATA%\tokenmon\`
(Windows) or `~/.config/tokenmon/` (elsewhere); the TUI reuses the same
collection path, rewrites the file on every tick, and aggregates every device
file in the folder into a fleet view. `Tab` cycles hosts / by-client /
by-model; `1`/`2`/`3` switch the today/month/allTime window. Hosts whose
today window has ended are excluded from the fleet totals and rendered
grayed out.

Environment:

- `TOKENMON_ALL_TIME_SINCE` — all-time window epoch (default `2024-01-01`)
- `TOKENMON_DATA_DIR` — devices directory for reads and writes (tests / shared
  folders); a relative path is resolved against the exe's directory
- `TOKENMON_NETDISK_DIR` — optional netdisk mirror directory; same
  relative-path rule
- `TOKENMON_MODEL_PRICING` — explicit `model-pricing.json` path (relative
  paths resolve against the exe's directory)

## Custom model pricing

By default every model is priced from tokscale's pulled/built-in dataset
(litellm et al.). To override the price of one or more models, create a
`model-pricing.json` — the same shape as tokscale's own `custom-pricing.json`:

```json
{
  "models": {
    "deepseek-v4-flash-0731": {
      "input_cost_per_million_tokens": 0.44,
      "output_cost_per_million_tokens": 1.32,
      "cache_read_input_token_cost_per_million_tokens": 0.014
    }
  }
}
```

All `CustomModelPricing` fields are accepted (per-million and per-token,
plus the 128k/200k/256k/272k tiers); at least an input or output price is
required. A rate of `0.0` means "free". Model names match case-insensitively.

The file is looked up in this order: `TOKENMON_MODEL_PRICING`, then
`model-pricing.json` next to the exe (portable deployment — the synced folder
carries one pricing file for the whole fleet), then
`%APPDATA%\tokenmon\model-pricing.json` (or `~/.config/tokenmon/…`).

Semantics:

- A model **not listed** keeps its pulled/built-in price ("default pull").
- A **listed** model overrides the pulled price from then on.
- **Removing** the entry (or the whole file) restores the pulled price —
  tokenmon also cleans the entry out of tokscale's own pricing file.

Each scan merges this file into tokscale's `custom-pricing.json` (entries you
wrote there by hand are preserved; tokenmon's entries win on conflicts) and
records what it managed in a local `managed-pricing.json` snapshot, which is
what makes removal work. A broken config or an unreadable tokscale file only
warns — collection continues with the previous prices.

Pricing is loaded once per process: `collect --once` always applies the
current file, while a running TUI picks up changes after a restart.

`tokenmon pricing` prints the effective config, the managed snapshot, and the
tokscale target file for verification.

## Netdisk mirroring

When `TOKENMON_NETDISK_DIR` points at a synced folder (Baidu Sync, OneDrive,
…), every collection tick also writes `<deviceId>.json` there — the same
filename and content as the local copy — so another host can aggregate it from
the shared folder. Both `collect --once` and the TUI do this after the local
write succeeds.

The mirror write is throttled: it is skipped when the content is unchanged and
the last mirror write was under 5 minutes ago, so the file doubles as a
liveness heartbeat without hammering the sync client on every 60s tick. The
mirror file is written atomically (`tmp` + rename) with 3 retries for transient
lockups by the sync client. A mirror failure only logs a warning — the local
record is already written and stays authoritative.

Without `TOKENMON_NETDISK_DIR` set, no mirror directory is created and no
extra writes happen.

## Multi-host deployment

One shared netdisk folder + one `tokenmon` per machine is the whole setup:

1. On every machine, set `TOKENMON_NETDISK_DIR` to the same synced folder
   (e.g. `D:\BaiduSync\devices` on each host).
2. Run `tokenmon tui` (or schedule `tokenmon collect --once`).

The TUI aggregates the local devices folder **and** the shared netdisk folder:
its own record plus every other host's mirrored file. Each host appears as one
row (newest `updatedAt` wins if a host is reachable through both paths), and
its today/month windows count into the fleet totals only while they are open.
The host table sorts by usage, so the busiest machine is on top.

Freshness is shown per host as "X s/m/h/d ago" from that host's `updatedAt`.
A host whose last write is old (machine off, netdisk not syncing) still keeps
its allTime contribution — only its expired today/month windows drop out —
and its row renders grayed. A brand-new `tui` on the receiving side picks up
another host's row on the next 60s scan, once the sync client has delivered
the file.

## Portable deployment (one folder per fleet)

The binary is self-contained (no install, no service), so the simplest layout
is one synced folder holding the exe and its data side by side:

```text
D:\BaiduSyncdisk\个人\9_tokenmon-app\
├── tokenmon.exe
└── devices\                 ← created on first run
    ├── vizzinitx3-53c71c.json    (machine A)
    └── desktop-b-3f8a2c.json     (machine B, synced over)
```

On every machine, point the data dir at that same synced folder with a
relative path — it is resolved against the exe's own directory, so the same
value works on any machine regardless of drive letters:

```powershell
[Environment]::SetEnvironmentVariable('TOKENMON_DATA_DIR', 'devices', 'User')
```

Each machine then reads and writes the same `devices\` folder: it drops its
own device record there (atomic write), the sync client uploads it, the other
machine downloads it and shows both rows on its next scan. There is no
separate mirror step in this mode — leave `TOKENMON_NETDISK_DIR` unset. The
two machines still write distinct files because each device id is derived
from its own hostname + machine fingerprint.

Absolute paths keep working too, and `TOKENMON_NETDISK_DIR` follows the same
relative-path rule when you want the local+mirror layout described above.

### Clients that need a manual sync

Cursor and Antigravity only publish usable data after a sync step, and v1 does
not trigger it automatically. If you track those clients, run the sync yourself
(periodically, or before checking the TUI):

```text
tokscale sync              # Cursor
tokscale antigravity sync  # Antigravity
```

Until the first sync succeeds, those clients read as 0 — that is expected, not
a collection bug.

## Semantics notes

- Token totals come from tokscale-core's authoritative `DailyTotals.tokens`,
  which includes reasoning tokens. The `input`/`output`/`cacheRead`/
  `cacheWrite` components are informational and do not sum to `totalTokens`
  on clients that report reasoning as a disjoint bucket.
- M1 reconciliation: `collect --once` totals match
  `tokscale --json --today/--month/--since` exactly (verified back-to-back).
