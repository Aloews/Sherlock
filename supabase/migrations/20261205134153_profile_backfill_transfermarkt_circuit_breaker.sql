-- Transfermarkt profile backfill circuit breaker.
-- Additive: does not delete or reclassify any existing profile_backfill_jobs.
-- Blocked provider tasks are paused, while other task types remain claimable.

create table if not exists public.profile_backfill_provider_health (
  provider text primary key check (provider in ('soccerwiki', 'transfermarkt', 'wikidata')),
  failure_streak integer not null default 0 check (failure_streak >= 0),
  cooldown_until timestamptz,
  last_http_status integer,
  last_failure_class text,
  last_error text,
  checked_at timestamptz not null default now(),
  updated_at timestamptz not null default now()
);

alter table public.profile_backfill_provider_health enable row level security;
revoke all on public.profile_backfill_provider_health from anon, authenticated;
grant select, insert, update, delete on public.profile_backfill_provider_health to service_role;

create or replace function public.record_profile_backfill_provider_result(
  p_provider text,
  p_success boolean,
  p_http_status integer default null,
  p_failure_class text default null,
  p_error text default null,
  p_retry_after_seconds integer default null
)
returns timestamptz
language plpgsql
security definer
set search_path to 'public'
as $function$
declare
  v_streak integer := 0;
  v_base_minutes integer := 60;
  v_cooldown_minutes integer := 0;
  v_until timestamptz;
begin
  if p_provider not in ('soccerwiki', 'transfermarkt', 'wikidata') then
    raise exception 'unsupported profile provider' using errcode = '22023';
  end if;

  select failure_streak
    into v_streak
    from public.profile_backfill_provider_health
   where provider = p_provider
   for update;

  v_streak := coalesce(v_streak, 0);

  if coalesce(p_success, false) then
    insert into public.profile_backfill_provider_health (
      provider, failure_streak, cooldown_until, last_http_status,
      last_failure_class, last_error, checked_at, updated_at
    )
    values (p_provider, 0, null, p_http_status, null, null, now(), now())
    on conflict (provider) do update
      set failure_streak = 0,
          cooldown_until = null,
          last_http_status = excluded.last_http_status,
          last_failure_class = null,
          last_error = null,
          checked_at = now(),
          updated_at = now();
    return null;
  end if;

  if p_http_status = 403 then
    v_base_minutes := 720; -- 12 hours for CloudFront/anti-bot blocks
  elsif p_http_status = 429 then
    v_base_minutes := greatest(
      15,
      least(1440, ceil(coalesce(p_retry_after_seconds, 21600)::numeric / 60)::integer)
    );
  elsif p_http_status = 202 then
    v_base_minutes := 240; -- empty accepted response is transient, never no_data
  elsif p_http_status between 500 and 599 then
    v_base_minutes := 60;
  elsif coalesce(p_failure_class, '') in ('challenge', 'empty_response', 'blocked') then
    v_base_minutes := 360;
  else
    v_base_minutes := 60;
  end if;

  v_cooldown_minutes := least(
    10080,
    v_base_minutes * (power(2::numeric, least(v_streak, 4)))::integer
  );
  v_until := now() + make_interval(mins => v_cooldown_minutes);

  insert into public.profile_backfill_provider_health (
    provider, failure_streak, cooldown_until, last_http_status,
    last_failure_class, last_error, checked_at, updated_at
  )
  values (
    p_provider, v_streak + 1, v_until, p_http_status,
    left(coalesce(p_failure_class, 'transient'), 80),
    left(coalesce(p_error, 'provider temporarily unavailable'), 2000),
    now(), now()
  )
  on conflict (provider) do update
    set failure_streak = public.profile_backfill_provider_health.failure_streak + 1,
        cooldown_until = excluded.cooldown_until,
        last_http_status = excluded.last_http_status,
        last_failure_class = excluded.last_failure_class,
        last_error = excluded.last_error,
        checked_at = now(),
        updated_at = now()
  returning cooldown_until into v_until;

  return v_until;
end;
$function$;

revoke all on function public.record_profile_backfill_provider_result(text, boolean, integer, text, text, integer) from public, anon, authenticated;
grant execute on function public.record_profile_backfill_provider_result(text, boolean, integer, text, text, integer) to service_role;

create or replace function public.claim_profile_backfill_jobs(
  p_limit integer default 20,
  p_lease_minutes integer default 45
)
returns setof public.profile_backfill_jobs
language plpgsql
security definer
set search_path to 'public'
as $function$
declare
  v_last_task_type text;
  v_job public.profile_backfill_jobs%rowtype;
  v_task_order text[] := array['photo_qid','photo_tm','photo_sw','season_stats'];
  v_i integer;
  v_last_position integer;
  v_tm_probe_claimed boolean := false;
begin
  if p_limit is null or p_limit < 1 or p_limit > 100
     or p_lease_minutes is null or p_lease_minutes < 5 or p_lease_minutes > 240 then
    raise exception 'invalid claim limits' using errcode = '22023';
  end if;

  insert into public.profile_backfill_claim_cursor(singleton,last_task_type)
  values (true,null)
  on conflict (singleton) do nothing;

  for v_i in 1..p_limit loop
    select last_task_type
      into v_last_task_type
      from public.profile_backfill_claim_cursor
     where singleton=true
     for update;

    v_last_position := array_position(v_task_order,v_last_task_type);

    select j.*
      into v_job
      from public.profile_backfill_jobs j
     where (
       j.task_type <> 'photo_tm'
       or (
         not v_tm_probe_claimed
         and not exists (
           select 1
             from public.profile_backfill_provider_health h
            where h.provider='transfermarkt'
              and h.cooldown_until > now()
         )
       )
     )
       and (
         (j.status='pending' and j.attempts < j.max_attempts
          and (j.attempts=0 or j.updated_at < now()-interval '60 minutes'))
         or
         (j.status='running' and j.updated_at < now()-make_interval(mins=>p_lease_minutes))
       )
     order by
       case when j.status='running' then 0 else 1 end,
       case
         when v_last_position is null then array_position(v_task_order,j.task_type)
         else mod(
           array_position(v_task_order,j.task_type) - v_last_position - 1
           + array_length(v_task_order,1),
           array_length(v_task_order,1)
         )
       end,
       j.priority desc,
       j.created_at,
       j.id
     for update of j skip locked
     limit 1;

    if not found then
      exit;
    end if;

    update public.profile_backfill_jobs j
       set status='running',
           attempts=least(j.attempts+1,j.max_attempts),
           updated_at=now(),
           last_error=null
     where j.id=v_job.id
     returning j.* into v_job;

    if v_job.task_type = 'photo_tm' then
      v_tm_probe_claimed := true;
    end if;

    update public.profile_backfill_claim_cursor
       set last_task_type=v_job.task_type,
           updated_at=now()
     where singleton=true;

    return next v_job;
  end loop;

  return;
end;
$function$;

create or replace function public.finish_profile_backfill_job(
  p_job_id bigint,
  p_verified boolean,
  p_no_data boolean default false,
  p_error text default null
)
returns text
language plpgsql
security definer
set search_path to 'public'
as $function$
declare
  v_job public.profile_backfill_jobs%rowtype;
  v_status integer;
  v_blocked boolean := false;
  v_empty boolean := false;
  v_challenge boolean := false;
  v_transport boolean := false;
  v_healthy_profile boolean := false;
  v_failure_class text;
begin
  select * into v_job
    from public.profile_backfill_jobs
   where id=p_job_id
   for update;

  if not found then
    raise exception 'profile backfill job not found' using errcode='P0002';
  end if;
  if v_job.status <> 'running' then
    raise exception 'profile backfill job is not running' using errcode='22023';
  end if;

  if v_job.task_type = 'photo_tm' and p_error is not null then
    v_status := nullif(substring(p_error from 'status[=: ]+([0-9]{3})'), '')::integer;
    v_blocked := v_status in (403,429)
      or p_error ~* '(blocked_http|cloudfront|access.denied|robot.check|rate.limit)';
    v_empty := (v_status = 202 and p_error ~* 'bytes=0')
      or p_error ~* 'transient_empty_response';
    v_challenge := p_error ~* '(challenge=|just_a_moment|verify.you.are.human|checking.your.browser|captcha)';
    v_transport := p_error ~* '(no_response|timeout|connection.reset|connection.error|temporarily.unavailable)';
    v_healthy_profile := v_status = 200
      and p_error ~* 'shell=1'
      and not (v_blocked or v_empty or v_challenge or v_transport);

    if v_blocked or v_empty or v_challenge or v_transport or (v_status between 500 and 599) then
      v_failure_class := case
        when v_blocked then 'blocked'
        when v_empty then 'empty_response'
        when v_challenge then 'challenge'
        else 'transient'
      end;
      perform public.record_profile_backfill_provider_result(
        'transfermarkt', false, v_status, v_failure_class, p_error, null
      );
    elsif v_healthy_profile then
      -- A valid profile shell with no portrait is a genuine per-player no_data,
      -- but proves the provider is responding and resets its circuit breaker.
      perform public.record_profile_backfill_provider_result(
        'transfermarkt', true, v_status, null, null, null
      );
    end if;
  end if;

  if p_verified then
    update public.profile_backfill_jobs
       set status='succeeded',verified_at=now(),updated_at=now(),last_error=null
     where id=p_job_id;
    return 'succeeded';
  elsif p_no_data then
    update public.profile_backfill_jobs
       set status='no_data',verified_at=now(),updated_at=now(),
           last_error=left(coalesce(p_error,'source returned no matching data'),2000)
     where id=p_job_id;
    return 'no_data';
  elsif v_job.attempts >= v_job.max_attempts then
    update public.profile_backfill_jobs
       set status='failed',updated_at=now(),last_error=left(coalesce(p_error,'verification failed'),2000)
     where id=p_job_id;
    return 'failed';
  else
    update public.profile_backfill_jobs
       set status='pending',updated_at=now(),last_error=left(coalesce(p_error,'verification failed'),2000)
     where id=p_job_id;
    return 'pending';
  end if;
end;
$function$;

-- Live diagnostics on 2026-12-05:
-- 955 empty HTTP 202 responses, 52 HTTP 403 responses, 2 HTTP 200 challenges.
-- Keep pending jobs untouched; open a temporary provider-wide circuit instead.
insert into public.profile_backfill_provider_health (
  provider, failure_streak, cooldown_until, last_http_status,
  last_failure_class, last_error, checked_at, updated_at
)
values (
  'transfermarkt', 2, now() + interval '12 hours', 202,
  'empty_response_and_blocked',
  'Circuit opened after repeated empty HTTP 202 (955 failed jobs), HTTP 403 (52), and 2 HTTP 200 challenge pages observed 2026-12-05.',
  now(), now()
)
on conflict (provider) do update
  set failure_streak = greatest(public.profile_backfill_provider_health.failure_streak, 2),
      cooldown_until = greatest(
        coalesce(public.profile_backfill_provider_health.cooldown_until, '-infinity'::timestamptz),
        excluded.cooldown_until
      ),
      last_http_status = excluded.last_http_status,
      last_failure_class = excluded.last_failure_class,
      last_error = excluded.last_error,
      checked_at = now(),
      updated_at = now();
