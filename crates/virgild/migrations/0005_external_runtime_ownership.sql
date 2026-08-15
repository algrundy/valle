-- Runtime instances belong to the privileged cluster agent and Kubernetes.
-- Virgild stores desired tram workloads and rollout status, not container IDs.
DROP TABLE IF EXISTS deployment_instances;
