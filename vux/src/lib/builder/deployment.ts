export type Submission = {
	submissionId: string;
	status: string;
	sourceDigest: string;
	diagnostic: string;
	deployments: {
		deploymentId: string;
		worldId: string;
		revision: bigint;
		rollbackOf: string;
		status: string;
		runners: { runnerId: string; lane: string; status: string; lastError: string }[];
	}[];
};

export function submissionNotice(submission: Submission): {
	tone: 'ok' | 'bad' | 'info'; text: string; terminal: boolean;
} {
	const deployments = submission.deployments;
	const failed = deployments.find((deployment) => deployment.status === 'failed');
	if (submission.status === 'rejected' || failed) {
		const error = failed?.runners.find((runner) => runner.lastError)?.lastError;
		return { tone: 'bad', terminal: true, text: submission.diagnostic || error || 'Valled could not deploy this assembly. Check the daemon logs.' };
	}
	if (deployments.length > 0 && deployments.every((deployment) => deployment.status === 'healthy'
		&& deployment.runners.length > 0 && deployment.runners.every((runner) => runner.status === 'healthy'))) {
		return { tone: 'ok', terminal: true, text: 'Deployed — Valled reports all runners healthy. No ingestion job has been started.' };
	}
	if (deployments.length > 0 && deployments.every((deployment) => deployment.status === 'stopped')) {
		return { tone: 'info', terminal: true, text: 'This deployment has been stopped.' };
	}
	return { tone: 'info', terminal: false, text: submission.status === 'compiled'
		? 'Compiled — waiting for Valled to report healthy runners. Plan-only mode does not start containers.'
		: `Submitted to Valled · ${submission.status}. Waiting for deployment.` };
}
