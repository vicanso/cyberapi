-- Step 4: optional saved RunPlan target on monitors (MySQL lacks ADD COLUMN IF NOT EXISTS).
ALTER TABLE monitors ADD COLUMN plan_id VARCHAR(64) NULL;
