-- Lian (涟) M4 Cloud Sync Control Plane Schema & Strict RLS
-- Apply via Supabase CLI (`supabase db push`) or Supabase Dashboard SQL Editor.
--
-- Architecture:
--   - Control Plane (Postgres + RLS): nodes, boards, stripped task summaries (NO `raw` stdout!), action queue.
--   - Live Data Plane (Supabase Realtime Broadcast): ephemeral live status transitions & remote actions
--     on channel `lian:user:<user_id>` (zero high-frequency Postgres write amplification).

begin;

-- Shared updated_at trigger function (SECURITY INVOKER, empty search_path)
create or replace function public.lian_touch_updated_at()
returns trigger
language plpgsql
security invoker
set search_path = ''
as $$
begin
  new.updated_at = now();
  return new;
end;
$$;

-- 1. Registered Nodes per user
create table if not exists public.lian_nodes (
  user_id uuid not null references auth.users (id) on delete cascade,
  node_id text not null,
  hostname text not null,
  os text not null default 'unknown',
  arch text not null default 'unknown',
  version text not null default '0.1.0',
  public_key text,
  permission text not null default 'action' check (permission in ('read', 'action', 'admin')),
  online boolean not null default true,
  last_seen_at timestamptz not null default now(),
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now(),
  primary key (user_id, node_id)
);

create index if not exists idx_lian_nodes_user_seen
  on public.lian_nodes (user_id, last_seen_at desc);

drop trigger if exists trg_lian_nodes_updated_at on public.lian_nodes;
create trigger trg_lian_nodes_updated_at
  before update on public.lian_nodes
  for each row execute function public.lian_touch_updated_at();

-- 2. Synced Multi-Board Configurations
create table if not exists public.lian_boards (
  user_id uuid not null references auth.users (id) on delete cascade,
  board_id text not null,
  name text not null,
  description text,
  layout text not null default 'columns',
  widgets_json jsonb not null default '[]'::jsonb,
  updated_at timestamptz not null default now(),
  primary key (user_id, board_id)
);

create index if not exists idx_lian_boards_user_updated
  on public.lian_boards (user_id, updated_at desc);

drop trigger if exists trg_lian_boards_updated_at on public.lian_boards;
create trigger trg_lian_boards_updated_at
  before update on public.lian_boards
  for each row execute function public.lian_touch_updated_at();

-- 3. Last-Known Task Summaries (Control Plane snapshot; `raw` output intentionally excluded)
create table if not exists public.lian_task_snapshots (
  user_id uuid not null references auth.users (id) on delete cascade,
  node_id text not null,
  task_id text not null,
  source_id text not null,
  parent_id text,
  kind text not null default 'custom',
  title text not null,
  status text not null default 'unknown',
  severity text not null default 'info',
  badge text not null default '',
  summary text not null default '',
  tags text[] not null default '{}'::text[],
  metrics_json jsonb not null default '[]'::jsonb,
  actions_json jsonb not null default '[]'::jsonb,
  updated_at timestamptz not null default now(),
  primary key (user_id, node_id, task_id)
);

create index if not exists idx_lian_tasks_user_status_updated
  on public.lian_task_snapshots (user_id, status, updated_at desc);

create index if not exists idx_lian_tasks_user_node
  on public.lian_task_snapshots (user_id, node_id);

drop trigger if exists trg_lian_tasks_updated_at on public.lian_task_snapshots;
create trigger trg_lian_tasks_updated_at
  before update on public.lian_task_snapshots
  for each row execute function public.lian_touch_updated_at();

-- 4. Remote Action Relay Queue (durable fallback alongside Realtime Broadcast)
create table if not exists public.lian_action_requests (
  id uuid primary key default gen_random_uuid(),
  user_id uuid not null references auth.users (id) on delete cascade,
  target_node_id text not null,
  task_id text not null,
  action_id text not null,
  status text not null default 'pending' check (status in ('pending', 'completed', 'failed')),
  result_ok boolean,
  result_message text,
  created_at timestamptz not null default now(),
  completed_at timestamptz
);

create index if not exists idx_lian_actions_pending
  on public.lian_action_requests (user_id, target_node_id, status, created_at desc)
  where status = 'pending';

-- 5. Mobile / Web Companion Push Device Registry (M4.3)
create table if not exists public.lian_push_devices (
  user_id uuid not null references auth.users (id) on delete cascade,
  device_id text not null,
  platform text not null check (platform in ('ios', 'android', 'web')),
  device_name text not null default 'companion',
  push_token text,
  alerts_enabled boolean not null default true,
  last_active_at timestamptz not null default now(),
  updated_at timestamptz not null default now(),
  primary key (user_id, device_id)
);

create index if not exists idx_lian_push_devices_user_active
  on public.lian_push_devices (user_id, alerts_enabled, last_active_at desc);

drop trigger if exists trg_lian_push_devices_updated_at on public.lian_push_devices;
create trigger trg_lian_push_devices_updated_at
  before update on public.lian_push_devices
  for each row execute function public.lian_touch_updated_at();

-- ============================================================================
-- Strict Row-Level Security (RLS) & Explicit Grants
-- ============================================================================

revoke all on public.lian_nodes from anon, public;
revoke all on public.lian_boards from anon, public;
revoke all on public.lian_task_snapshots from anon, public;
revoke all on public.lian_action_requests from anon, public;
revoke all on public.lian_push_devices from anon, public;

grant select, insert, update, delete on public.lian_nodes to authenticated;
grant select, insert, update, delete on public.lian_boards to authenticated;
grant select, insert, update, delete on public.lian_task_snapshots to authenticated;
grant select, insert, update, delete on public.lian_action_requests to authenticated;
grant select, insert, update, delete on public.lian_push_devices to authenticated;

alter table public.lian_nodes enable row level security;
alter table public.lian_boards enable row level security;
alter table public.lian_task_snapshots enable row level security;
alter table public.lian_action_requests enable row level security;
alter table public.lian_push_devices enable row level security;

-- lian_nodes policies
drop policy if exists "lian_nodes_select_own" on public.lian_nodes;
create policy "lian_nodes_select_own" on public.lian_nodes
  for select to authenticated
  using ((select auth.uid()) = user_id);

drop policy if exists "lian_nodes_insert_own" on public.lian_nodes;
create policy "lian_nodes_insert_own" on public.lian_nodes
  for insert to authenticated
  with check ((select auth.uid()) = user_id);

drop policy if exists "lian_nodes_update_own" on public.lian_nodes;
create policy "lian_nodes_update_own" on public.lian_nodes
  for update to authenticated
  using ((select auth.uid()) = user_id)
  with check ((select auth.uid()) = user_id);

drop policy if exists "lian_nodes_delete_own" on public.lian_nodes;
create policy "lian_nodes_delete_own" on public.lian_nodes
  for delete to authenticated
  using ((select auth.uid()) = user_id);

-- lian_boards policies
drop policy if exists "lian_boards_select_own" on public.lian_boards;
create policy "lian_boards_select_own" on public.lian_boards
  for select to authenticated
  using ((select auth.uid()) = user_id);

drop policy if exists "lian_boards_insert_own" on public.lian_boards;
create policy "lian_boards_insert_own" on public.lian_boards
  for insert to authenticated
  with check ((select auth.uid()) = user_id);

drop policy if exists "lian_boards_update_own" on public.lian_boards;
create policy "lian_boards_update_own" on public.lian_boards
  for update to authenticated
  using ((select auth.uid()) = user_id)
  with check ((select auth.uid()) = user_id);

drop policy if exists "lian_boards_delete_own" on public.lian_boards;
create policy "lian_boards_delete_own" on public.lian_boards
  for delete to authenticated
  using ((select auth.uid()) = user_id);

-- lian_task_snapshots policies
drop policy if exists "lian_tasks_select_own" on public.lian_task_snapshots;
create policy "lian_tasks_select_own" on public.lian_task_snapshots
  for select to authenticated
  using ((select auth.uid()) = user_id);

drop policy if exists "lian_tasks_insert_own" on public.lian_task_snapshots;
create policy "lian_tasks_insert_own" on public.lian_task_snapshots
  for insert to authenticated
  with check ((select auth.uid()) = user_id);

drop policy if exists "lian_tasks_update_own" on public.lian_task_snapshots;
create policy "lian_tasks_update_own" on public.lian_task_snapshots
  for update to authenticated
  using ((select auth.uid()) = user_id)
  with check ((select auth.uid()) = user_id);

drop policy if exists "lian_tasks_delete_own" on public.lian_task_snapshots;
create policy "lian_tasks_delete_own" on public.lian_task_snapshots
  for delete to authenticated
  using ((select auth.uid()) = user_id);

-- lian_action_requests policies
drop policy if exists "lian_actions_select_own" on public.lian_action_requests;
create policy "lian_actions_select_own" on public.lian_action_requests
  for select to authenticated
  using ((select auth.uid()) = user_id);

drop policy if exists "lian_actions_insert_own" on public.lian_action_requests;
create policy "lian_actions_insert_own" on public.lian_action_requests
  for insert to authenticated
  with check ((select auth.uid()) = user_id);

drop policy if exists "lian_actions_update_own" on public.lian_action_requests;
create policy "lian_actions_update_own" on public.lian_action_requests
  for update to authenticated
  using ((select auth.uid()) = user_id)
  with check ((select auth.uid()) = user_id);

drop policy if exists "lian_actions_delete_own" on public.lian_action_requests;
create policy "lian_actions_delete_own" on public.lian_action_requests
  for delete to authenticated
  using ((select auth.uid()) = user_id);

-- lian_push_devices policies
drop policy if exists "lian_push_devices_select_own" on public.lian_push_devices;
create policy "lian_push_devices_select_own" on public.lian_push_devices
  for select to authenticated
  using ((select auth.uid()) = user_id);

drop policy if exists "lian_push_devices_insert_own" on public.lian_push_devices;
create policy "lian_push_devices_insert_own" on public.lian_push_devices
  for insert to authenticated
  with check ((select auth.uid()) = user_id);

drop policy if exists "lian_push_devices_update_own" on public.lian_push_devices;
create policy "lian_push_devices_update_own" on public.lian_push_devices
  for update to authenticated
  using ((select auth.uid()) = user_id)
  with check ((select auth.uid()) = user_id);

drop policy if exists "lian_push_devices_delete_own" on public.lian_push_devices;
create policy "lian_push_devices_delete_own" on public.lian_push_devices
  for delete to authenticated
  using ((select auth.uid()) = user_id);

commit;
