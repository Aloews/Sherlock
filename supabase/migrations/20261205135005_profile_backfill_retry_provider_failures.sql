-- Retry the 1,009 Transfermarkt profile jobs that were exhausted by
-- provider-wide HTTP 202 empty responses and 403/challenge responses.
-- Keep the original error for audit. The provider circuit must still be open
-- before requeueing; claim_profile_backfill_jobs will not issue TM requests
-- until the cooldown expires, and it allows at most one TM probe per batch.

alter table public.profile_backfill_jobs
  add column if not exists provider_previous_error text;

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
  v_provider_transient boolean := false;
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
    v_transport := p_error ~* '(no_response|timeout|connection.reset|connection.error|temporarily.unavailable|transient_transport)';
    v_provider_transient := v_blocked or v_empty or v_challenge or v_transport
      or (v_status between 500 and 599);
    v_healthy_profile := v_status = 200
      and p_error ~* 'shell=1'
      and not v_provider_transient;

    if v_provider_transient then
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
      -- A valid player profile shell with no portrait is a per-player no_data
      -- result and also confirms Transfermarkt is responding again.
      perform public.record_profile_backfill_provider_result(
        'transfermarkt', true, v_status, null, null, null
      );
    end if;
  end if;

  -- A verified fallback photo wins even when Transfermarkt itself was blocked.
  if p_verified then
    update public.profile_backfill_jobs
       set status='succeeded',verified_at=now(),updated_at=now(),last_error=null
     where id=p_job_id;
    return 'succeeded';
  end if;

  -- Provider outages and challenge pages are retryable, even if a legacy
  -- caller incorrectly classified "zero photos found" as p_no_data=true.
  if v_provider_transient then
    if v_job.attempts >= v_job.max_attempts then
      update public.profile_backfill_jobs
         set status='failed',
             updated_at=now(),
             last_error=left(coalesce(p_error,'Transfermarkt provider temporarily unavailable'),2000)
       where id=p_job_id;
      return 'failed';
    else
      update public.profile_backfill_jobs
         set status='pending',
             updated_at=now(),
             last_error=left(coalesce(p_error,'Transfermarkt provider temporarily unavailable'),2000)
       where id=p_job_id;
      return 'pending';
    end if;
  end if;

  if p_no_data then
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

-- Requeue only exhausted TM jobs matching known provider-wide transient
-- responses, and only while the circuit is open. The count is environment-
-- specific, so this migration is intentionally idempotent and has no hardcoded
-- production row-count assertion.
update public.profile_backfill_jobs
   set provider_previous_error = coalesce(provider_previous_error, last_error),
       status = 'pending',
       max_attempts = least(10, greatest(max_attempts, attempts + 3)),
       updated_at = now()
 where task_type='photo_tm'
   and status='failed'
   and last_error ~* '(status[=: ]+202|transient_empty_response|status[=: ]+403|blocked_http|cloudfront|challenge=|just_a_moment|checking.your.browser|captcha|status[=: ]+429)'
   and exists (
     select 1
       from public.profile_backfill_provider_health h
      where h.provider='transfermarkt'
        and h.cooldown_until > now()
   );

select status, task_type, count(*)::bigint as jobs
  from public.profile_backfill_jobs
 where task_type='photo_tm'
 group by status, task_type
 order by status;
