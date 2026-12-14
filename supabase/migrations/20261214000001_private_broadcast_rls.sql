-- Phoenix wire topic: realtime:lian:user:<uid>.
-- Realtime Authorization exposes the logical topic (without realtime:) via
-- realtime.topic(). Clients must join with config.private = true.
-- realtime.messages is managed by Supabase and already has RLS enabled;
-- do not ALTER the managed table or grant broader table privileges here.
begin;

create policy "lian_broadcast_read_own"
on realtime.messages
for select to authenticated
using (
  extension = 'broadcast'
  and (select auth.uid()) is not null
  and topic = 'lian:user:' || (select auth.uid())::text
  and (select realtime.topic()) = topic
);

create policy "lian_broadcast_write_own"
on realtime.messages
for insert to authenticated
with check (
  extension = 'broadcast'
  and (select auth.uid()) is not null
  and topic = 'lian:user:' || (select auth.uid())::text
  and (select realtime.topic()) = topic
);

-- Permissive policies OR together. This restrictive guard prevents an existing
-- broad Broadcast policy from bypassing owner checks in the Lian namespace,
-- including for anon/PUBLIC, while leaving other applications' topics alone.
create policy "lian_broadcast_owner_guard"
on realtime.messages
as restrictive
for all to public
using (
  extension <> 'broadcast'
  or (topic not like 'lian:%' and (select realtime.topic()) not like 'lian:%')
  or (
    (select auth.uid()) is not null
    and topic = 'lian:user:' || (select auth.uid())::text
    and (select realtime.topic()) = topic
  )
)
with check (
  extension <> 'broadcast'
  or (topic not like 'lian:%' and (select realtime.topic()) not like 'lian:%')
  or (
    (select auth.uid()) is not null
    and topic = 'lian:user:' || (select auth.uid())::text
    and (select realtime.topic()) = topic
  )
);

commit;
