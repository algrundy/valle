// There is no authentication or workspace-selection surface in Vux yet, and
// VAPI itself still ignores `GetCatalogRequest.space_id` (see
// docs/vapi-todo.md, "make catalog lookup space/principal aware"). Composer
// routes take `spaceId` from the URL (`/build/[space]/[world]`,
// `/facts/[space]`) instead of a hardcoded constant, so switching space is a
// navigation, not a code change, and different spaces' drafts never collide.
//
// `DEFAULT_SPACE` exists only for the two entry points that don't yet carry
// a space in their own URL (the bare `/build` and `/worlds` listings) — it
// names the one space this app's fixtures and tests actually model today.
// Replace it with a real selection surface once workspace identity exists;
// don't mistake it for one in the meantime.
export const DEFAULT_SPACE = 'sec-research';
