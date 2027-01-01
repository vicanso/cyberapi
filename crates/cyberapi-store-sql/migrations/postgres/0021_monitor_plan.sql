-- Step 4: optional saved RunPlan target on monitors (matches folder column width).
ALTER TABLE monitors ADD COLUMN IF NOT EXISTS plan_id VARCHAR(64);
