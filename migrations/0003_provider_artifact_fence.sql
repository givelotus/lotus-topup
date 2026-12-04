ALTER TABLE fulfillment_jobs
    ADD COLUMN artifact_issued boolean NOT NULL DEFAULT false;

-- There was already evidence of vendor success for an order awaiting its artifact.
UPDATE fulfillment_jobs AS f
SET artifact_issued = true
FROM orders AS o
WHERE o.id = f.order_id AND o.state IN ('pending_code', 'delivered');
