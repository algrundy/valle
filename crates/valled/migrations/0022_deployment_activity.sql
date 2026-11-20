-- Deployment activity uses the deployment prefix of the pinned dispatch subject.
CREATE INDEX dispatch_outbox_by_subject ON dispatch_outbox (subject COLLATE "C");
