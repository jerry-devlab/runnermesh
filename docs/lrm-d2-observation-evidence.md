# LRM-D2 observation evidence alignment

## Separated facets

`RunnerRecordView.observation` exposes independent read-only facets:

- `scm_state` — Windows Service query result when applicable
- `listener_state` — Listener/process facet
- `worker_present` — Worker presence
- `selector_present` / `selector_observation_unknown` — remote admission
- `ownership_verified` — control-readiness ownership
- `reason_code` — stable machine reason when a facet is incomplete or refused
- `observed_at_unix_ms` — observation time

Presentation status may remain `UNKNOWN` for control readiness while SCM or
resource samples are still reported. A missing resource sample stays distinct
from zero.

## Local Windows contract splits

- Sealed-closed session transports refuse mutation without consulting volatile
  host process evidence (`session.transport-closed-production-inert`).
- Simulated session transports always supply complete synthetic observation and
  do not fall through to host snapshots.
- SCM read-only queries apply Actions Runner process overlays only for
  recognized runner service images. Ordinary Windows services such as EventLog
  keep the SCM `dwCurrentState` mapping.

## Compatibility

Cached startup, the Agent-owned 15-minute full scan, and per-source retry
receipts are unchanged by this Goal. Installed `.desktop.8` remains a read-only
compatibility reference during source work.