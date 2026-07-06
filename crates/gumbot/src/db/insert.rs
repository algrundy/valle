pub const Q_INSERT: &str = r#"
INSERT INTO acquisition_queue (
                    provider,
                    dataset,
                    target_type,
                    target_key,
                    url,
                    status,
                    priority,
                    discovered_at
                )
                VALUES (?, ?, ?, ?, ?, 'pending', ?, datetime('now'))
                ON CONFLICT(provider, dataset, target_type, target_key)
                DO UPDATE SET
                    url = excluded.url,
                    priority = MIN(acquisition_queue.priority, excluded.priority),
                    status = CASE
                        WHEN acquisition_queue.status IN ('failed', 'completed')
                        THEN 'pending'
                        ELSE acquisition_queue.status
                    END,
                    next_attempt_at = NULL;
"#;
