// A UI edit-history stack for the canvas: add/remove/move/connect/
// disconnect/configure each push one snapshot. This is Undo for the
// drawing, not deployment rollback — rollback is a server operation on
// already-committed revisions and has no relationship to this stack.

import type { CanvasLayout, Composition } from './model';

export type Snapshot = { composition: Composition; layout: CanvasLayout };

const MAX_DEPTH = 50;

export class History {
	private past: Snapshot[] = [];
	private future: Snapshot[] = [];

	get canUndo(): boolean {
		return this.past.length > 0;
	}

	get canRedo(): boolean {
		return this.future.length > 0;
	}

	/** Call with the state as it was BEFORE the edit being applied. */
	push(snapshot: Snapshot): void {
		this.past.push(snapshot);
		if (this.past.length > MAX_DEPTH) this.past.shift();
		this.future = [];
	}

	undo(current: Snapshot): Snapshot | null {
		const previous = this.past.pop();
		if (!previous) return null;
		this.future.push(current);
		return previous;
	}

	redo(current: Snapshot): Snapshot | null {
		const next = this.future.pop();
		if (!next) return null;
		this.past.push(current);
		return next;
	}

	clear(): void {
		this.past = [];
		this.future = [];
	}
}
