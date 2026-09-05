/**
 * Framework-neutral query builder for the web client. These shapes mirror
 * valle.v1.QueryContract; generated protobuf clients can accept the result
 * directly. The frontend owns intent, never Valang syntax or parser ASTs.
 */

export const QUERY_CONTRACT_VERSION = 1;

export const PredicateOperator = {
  Eq: 1,
  NotEq: 2,
  GreaterThan: 3,
  GreaterOrEqual: 4,
  LessThan: 5,
  LessOrEqual: 6,
  Contains: 7,
  Prefix: 8,
} as const;

export const SortDirection = { Ascending: 1, Descending: 2 } as const;

export type ScalarValue =
  | { kind: { stringValue: string } }
  | { kind: { integerValue: bigint } }
  | { kind: { numberValue: number } }
  | { kind: { booleanValue: boolean } };

export interface QueryDraft {
  queryId: string;
  worldId: string;
  components: {
    all?: string[];
    any?: string[];
    none?: string[];
    changed?: string[];
  };
  predicates?: Array<{
    componentId: string;
    field: string;
    operator: number;
    value: ScalarValue;
  }>;
  projections: Array<{ componentId?: string; field: string; alias?: string }>;
  orderBy?: Array<{ field: string; direction: number }>;
  limit?: number;
}

export interface QueryContract extends QueryDraft {
  contractVersion: 1;
  components: {
    all: string[];
    any: string[];
    none: string[];
    changed: string[];
  };
  predicates: NonNullable<QueryDraft["predicates"]>;
  orderBy: NonNullable<QueryDraft["orderBy"]>;
  limit: number;
}

const ID = /^[A-Za-z0-9_.-]+$/;

export function buildQueryContract(draft: QueryDraft): QueryContract {
  requireId("queryId", draft.queryId);
  requireId("worldId", draft.worldId);
  const all = unique(draft.components.all);
  const any = unique(draft.components.any);
  const none = unique(draft.components.none);
  const changed = unique(draft.components.changed);
  if (all.length === 0 && any.length === 0) {
    throw new Error("A query must require at least one component");
  }
  for (const component of [...all, ...any, ...none, ...changed]) {
    requireId("component", component);
  }
  if (changed.some((component) => !all.includes(component) && !any.includes(component))) {
    throw new Error("Changed components must also occur in all or any");
  }
  if (draft.projections.length === 0) {
    throw new Error("At least one projection is required");
  }
  const limit = draft.limit ?? 100;
  if (!Number.isInteger(limit) || limit < 1 || limit > 1000) {
    throw new Error("Query limit must be an integer between 1 and 1000");
  }
  return {
    ...draft,
    contractVersion: QUERY_CONTRACT_VERSION,
    components: { all, any, none, changed },
    predicates: draft.predicates ?? [],
    orderBy: draft.orderBy ?? [],
    limit,
  };
}

function unique(values: string[] | undefined): string[] {
  return [...new Set(values ?? [])].sort();
}

function requireId(field: string, value: string): void {
  if (!ID.test(value)) throw new Error(`${field} is not a valid Valle identifier`);
}
