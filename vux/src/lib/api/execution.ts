import { createClient } from '@connectrpc/connect';
import { createGrpcWebTransport } from '@connectrpc/connect-web';
import { env } from '$env/dynamic/public';
import { ExecutionService } from './gen/valle/v1/vapi_pb';

export type ExecutionLogEvent = {
	sequence: number;
	stage: string;
	message: string;
};

export type WatchResult = {
	events: ExecutionLogEvent[];
	live: boolean;
};

const transport = createGrpcWebTransport({
	baseUrl: env.PUBLIC_VAPI_URL ?? 'http://127.0.0.1:50051'
});

const executionClient = createClient(ExecutionService, transport);

/** Streams every event for one execution and resolves once it completes.
 *  vapi's current implementation replays a short canned sequence — real,
 *  server-streamed data, just not tied to a real deployment yet — so this
 *  already exercises the whole streaming path end to end. */
export async function watchExecution(executionId: string): Promise<WatchResult> {
	try {
		const events: ExecutionLogEvent[] = [];
		for await (const event of executionClient.watchExecution({ executionId })) {
			events.push({ sequence: Number(event.sequence), stage: event.stage, message: event.message });
		}
		return { events, live: true };
	} catch (error) {
		console.warn(`vapi unavailable; showing a local run fixture for "${executionId}"`, error);
		return {
			events: ['accepted', 'acquiring', 'extracting', 'complete'].map((stage, index) => ({
				sequence: index + 1,
				stage,
				message: `local fixture reached ${stage}`
			})),
			live: false
		};
	}
}
