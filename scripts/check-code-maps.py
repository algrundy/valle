#!/usr/bin/env python3
"""Check maintained code-map links and selected source entry points, offline."""
import argparse
from pathlib import Path
import re
import sys
from urllib.parse import unquote, urlsplit


MAPS = {
    "valle": ("docs/code-map.md", "docs/documenting-code.md", "README.md"),
    "sact": ("docs/code-map.md",),
    "vact": ("docs/code-map.md",),
    "valagent": ("docs/code-map.md",),
    "vux": ("docs/code-map.md",),
}
# These are deliberate navigation landmarks, not a public API compatibility test.
LANDMARKS = {
    "valle/crates/valled/src/service/mod.rs": ("pub async fn schedule(",),
    "valle/crates/valled/src/daemon/mod.rs": ("async fn compile_submission(", "async fn actuate_and_verify("),
    "valle/crates/valled/src/deploy/kubernetes.rs": ("pub fn render(",),
    "valle/crates/valled/src/transport/dispatch.rs": ("pub async fn relay_once(",),
    "valle/crates/vworker/src/native_service_executor.rs": ("pub async fn execute_job(",),
    "valle/crates/vroster/src/workflow.rs": ("pub fn plan_result(", "pub async fn process_workflow_message("),
    "valle/crates/vapi/src/services/execution.rs": ("async fn schedule_document(", "async fn watch_execution("),
    "sact/crates/sact-runtime/src/server.rs": ("pub fn build_router(",),
    "vact/tools/vactl/src/publisher.rs": ("pub async fn package(", "pub async fn publish("),
    "valagent/crates/valagent-core/src/review.rs": ("pub async fn review(",),
    "valagent/crates/valagent-service/src/lib.rs": ("pub async fn invoke(",),
    "vux/src/lib/api/execution.ts": ("export async function watchExecution(",),
    "vux/desktop/valle-upload.mjs": ("export async function schedulePdf(",),
}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--workspace-root", type=Path, default=Path(__file__).resolve().parents[2])
    parser.add_argument("--require-siblings", action="store_true")
    args = parser.parse_args()
    root = args.workspace_root.resolve()
    missing = {repo for repo in MAPS if not (root / repo).is_dir()}
    errors = []
    if "valle" in missing:
        errors.append("workspace root must contain the Valle checkout")
    links = 0
    landmarks = 0
    for repo, files in MAPS.items():
        if repo in missing:
            continue
        for relative in files:
            document = root / repo / relative
            if not document.is_file():
                errors.append(f"missing maintained document: {document}")
                continue
            for match in re.finditer(r"\[[^\]\n]+\]\(([^)\n]+)\)", document.read_text()):
                raw = match.group(1).strip().strip("<>")
                parsed = urlsplit(raw)
                if parsed.scheme or parsed.netloc or not parsed.path:
                    continue
                target = (document.parent / unquote(parsed.path)).resolve()
                try:
                    target_repo = target.relative_to(root).parts[0]
                except (ValueError, IndexError):
                    target_repo = None
                if target_repo in missing:
                    continue
                links += 1
                if not target.exists():
                    line = document.read_text().count("\n", 0, match.start()) + 1
                    errors.append(f"{document}:{line}: missing target {raw}")
    for relative, symbols in LANDMARKS.items():
        if relative.split("/", 1)[0] in missing:
            continue
        path = root / relative
        if not path.is_file():
            errors.append(f"missing landmark file: {path}")
            continue
        text = path.read_text()
        for symbol in symbols:
            landmarks += 1
            if symbol not in text:
                errors.append(f"{path}: navigation landmark moved: {symbol}")
    if args.require_siblings and missing:
        errors.append("missing required sibling checkouts: " + ", ".join(sorted(missing)))
    elif missing:
        print("Skipped absent sibling checkouts: " + ", ".join(sorted(missing)))
    for error in errors:
        print(error, file=sys.stderr)
    print(f"Checked {links} local links and {landmarks} source landmarks; {len(errors)} errors.")
    return bool(errors)


if __name__ == "__main__":
    sys.exit(main())
