ALTER TABLE refund_jobs ADD COLUMN monitor_until timestamptz;

UPDATE refund_jobs
SET monitor_until = clock_timestamp() + interval '24 hours', due_at = clock_timestamp()
WHERE state = 'refunded' AND payload IS NOT NULL AND broadcast_id IS NOT NULL;
