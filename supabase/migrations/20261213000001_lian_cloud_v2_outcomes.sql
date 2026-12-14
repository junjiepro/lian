-- Add V2 outcome metadata to cloud snapshots; raw stdout remains local-only.
-- Existing table grants and per-user RLS policies also govern these columns.
begin;

alter table public.lian_task_snapshots
  add column if not exists space_id text,
  add column if not exists artifacts_json jsonb not null default '[]'::jsonb,
  add column if not exists decision_json jsonb,
  add column if not exists telemetry_json jsonb,
  add column if not exists context_capsule_id text;

commit;
