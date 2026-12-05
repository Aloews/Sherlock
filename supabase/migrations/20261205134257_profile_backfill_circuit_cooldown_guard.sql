-- Do not let already leased jobs extend an open provider circuit.
-- A successful response always clears the circuit. Failures during an active
-- cooldown only refresh diagnostics; they do not increase the streak or extend
-- cooldown_until.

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
  v_existing_until timestamptz;
  v_base_minutes integer := 60;
  v_cooldown_minutes integer := 0;
  v_until timestamptz;
begin
  if p_provider not in ('soccerwiki', 'transfermarkt', 'wikidata') then
    raise exception 'unsupported profile provider' using errcode = '22023';
  end if;

  select failure_streak, cooldown_until
    into v_streak, v_existing_until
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

  if v_existing_until is not null and v_existing_until > now() then
    update public.profile_backfill_provider_health
       set last_http_status = coalesce(p_http_status, last_http_status),
           last_failure_class = left(coalesce(p_failure_class, last_failure_class), 80),
           last_error = left(coalesce(p_error, last_error), 2000),
           checked_at = now(),
           updated_at = now()
     where provider = p_provider;
    return v_existing_until;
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

-- The existing 32-hour window was extended by tasks that had already been
-- leased before the circuit was installed. Reset to one conservative 12-hour
-- probe window; the corrected function prevents that in-flight batch extending it.
update public.profile_backfill_provider_health
   set failure_streak = 1,
       cooldown_until = now() + interval '12 hours',
       last_http_status = 202,
       last_failure_class = 'empty_response_and_blocked',
       last_error = 'Transfermarkt circuit reset to a bounded 12-hour pause after preventing in-flight jobs from extending an active cooldown.',
       checked_at = now(),
       updated_at = now()
 where provider = 'transfermarkt';
