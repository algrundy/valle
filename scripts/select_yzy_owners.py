#!/usr/bin/env python3
"""Select a varied 150-owner investigation cohort from a Dune CSV.

Reads the CSV once, without loading its rows into memory or making network calls.
The numbers rank candidates; the source transactions remain the evidence.
Amount fields retain the CSV's units and are not normalized token balances.

    python3 scripts/select_yzy_owners.py \
      /home/smackman/flatfoot-intelligence/data/yzy-dune-full.csv \
      --output /home/smackman/flatfoot-intelligence/data/yzy-owners-150.csv
"""

import argparse
import csv
import hashlib
import math
import sys
from dataclasses import dataclass, field
from datetime import datetime, timezone
from pathlib import Path

YZY_MINT = "DrZ26cKJDksVRWib3DVVsjo9eeXccc7hKhDJviiYEEZY"
BASE58 = frozenset("123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz")
REGISTERS = 64
CATEGORIES = (
    "early_recipients",
    "net_accumulators",
    "largest_senders",
    "connectors",
    "round_trip_activity",
    "usd_flow",
)
REQUIRED_COLUMNS = {
    "block_time", "tx_id", "from_owner", "to_owner", "amount",
    "amount_usd", "token_mint_address",
}


def owner_address(value: str, mint: str) -> str:
    value = value.strip()
    if value == mint or not 32 <= len(value) <= 44 or not set(value) <= BASE58:
        return ""
    return value


def number(value: str) -> float:
    try:
        result = float(value.strip())
        return abs(result) if math.isfinite(result) else 0.0
    except (ValueError, OverflowError):
        return 0.0


def timestamp(value: str) -> float | None:
    value = value.strip()
    if value.endswith(" UTC"):
        value = value[:-4].strip()
    if not value:
        return None
    try:
        numeric = float(value)
        if math.isfinite(numeric):
            return numeric / 1000 if numeric > 1e12 else numeric
    except ValueError:
        pass
    try:
        parsed = datetime.fromisoformat(value.replace("Z", "+00:00"))
        if parsed.tzinfo is None:
            parsed = parsed.replace(tzinfo=timezone.utc)
        return parsed.timestamp()
    except ValueError:
        return None


def utc(value: float | None) -> str:
    if value is None:
        return ""
    return datetime.fromtimestamp(value, timezone.utc).isoformat(timespec="seconds").replace("+00:00", "Z")


def add_peer(registers: bytearray, peer: str) -> None:
    value = int.from_bytes(hashlib.blake2b(peer.encode(), digest_size=8).digest(), "big")
    index = value & (REGISTERS - 1)
    remainder = value >> 6
    rank = 59 - remainder.bit_length() if remainder else 59
    registers[index] = max(registers[index], rank)


def approximate_peers(registers: bytearray) -> int:
    zeros = registers.count(0)
    estimate = 0.709 * REGISTERS**2 / sum(2.0 ** -r for r in registers)
    if estimate <= 2.5 * REGISTERS and zeros:
        estimate = REGISTERS * math.log(REGISTERS / zeros)
    return round(estimate)


@dataclass(slots=True)
class Owner:
    address: str
    first_seen: float | None = None
    first_received: float | None = None
    first_received_amount: float = 0.0
    last_seen: float | None = None
    example_tx_id: str = ""
    rows: int = 0
    received: float = 0.0
    sent: float = 0.0
    usd_flow: float = 0.0
    peers: bytearray = field(default_factory=lambda: bytearray(REGISTERS))

    def observe(self, when: float | None, tx_id: str, amount: float, usd: float,
                incoming: bool, peer: str) -> None:
        self.rows += 1
        self.received += amount if incoming else 0.0
        self.sent += 0.0 if incoming else amount
        self.usd_flow += usd
        if when is not None:
            if self.first_seen is None or when < self.first_seen:
                self.first_seen, self.example_tx_id = when, tx_id
            if self.last_seen is None or when > self.last_seen:
                self.last_seen = when
            if incoming and (self.first_received is None or when < self.first_received):
                self.first_received, self.first_received_amount = when, amount
            elif incoming and when == self.first_received:
                self.first_received_amount += amount
        elif not self.example_tx_id:
            self.example_tx_id = tx_id
        if peer:
            add_peer(self.peers, peer)


def collect(source: Path, mint: str) -> tuple[dict[str, Owner], float | None, int, int]:
    owners: dict[str, Owner] = {}
    rows = matches = 0
    first_time: float | None = None
    with source.open(newline="", encoding="utf-8-sig") as stream:
        reader = csv.DictReader(stream)
        missing = REQUIRED_COLUMNS - set(reader.fieldnames or ())
        if missing:
            raise ValueError(f"missing CSV columns: {', '.join(sorted(missing))}")
        for row in reader:
            rows += 1
            if row["token_mint_address"].strip() != mint:
                continue
            matches += 1
            sender = owner_address(row["from_owner"], mint)
            receiver = owner_address(row["to_owner"], mint)
            if sender == receiver:
                continue  # Token-account shuffles within one owner are not a peer edge.
            when = timestamp(row["block_time"])
            if when is not None and (first_time is None or when < first_time):
                first_time = when
            amount, usd = number(row["amount"]), number(row["amount_usd"])
            tx_id = row["tx_id"].strip()
            if sender:
                owners.setdefault(sender, Owner(sender)).observe(
                    when, tx_id, amount, usd, False, receiver)
            if receiver:
                owners.setdefault(receiver, Owner(receiver)).observe(
                    when, tx_id, amount, usd, True, sender)
    return owners, first_time, rows, matches


def rankings(owners: dict[str, Owner], first_time: float | None) -> dict[str, list[Owner]]:
    values = list(owners.values())
    early = [] if first_time is None else [
        owner for owner in values if owner.first_received is not None and owner.received > 0
    ]
    return {
        "early_recipients": sorted(early, key=lambda o: (
            -o.first_received_amount / (1 + max(0, o.first_received - first_time) / 3600), o.address)),
        "net_accumulators": sorted(
            (o for o in values if o.received > o.sent),
            key=lambda o: (-(o.received - o.sent), o.address)),
        "largest_senders": sorted(
            (o for o in values if o.sent > 0),
            key=lambda o: (-o.sent, -o.rows, o.address)),
        "connectors": sorted(
            (o for o in values if approximate_peers(o.peers) >= 2),
            key=lambda o: (-approximate_peers(o.peers), -o.rows, o.address)),
        "round_trip_activity": sorted(
            (o for o in values if min(o.received, o.sent) > 0),
            key=lambda o: (-min(o.received, o.sent), -o.rows, o.address)),
        "usd_flow": sorted(
            (o for o in values if o.usd_flow > 0),
            key=lambda o: (-o.usd_flow, o.address)),
    }


def choose(owners: dict[str, Owner], first_time: float | None,
           count: int) -> list[tuple[str, Owner]]:
    groups = rankings(owners, first_time)
    chosen: list[tuple[str, Owner]] = []
    seen: set[str] = set()
    quota = count // len(CATEGORIES)
    positions = {category: 0 for category in CATEGORIES}
    for category in CATEGORIES:
        added = 0
        group = groups[category]
        while added < quota and positions[category] < len(group):
            owner = group[positions[category]]
            positions[category] += 1
            if owner.address not in seen:
                chosen.append((category, owner))
                seen.add(owner.address)
                added += 1
    # Fill unused seats fairly if a category had too few distinct candidates.
    while len(chosen) < count:
        progressed = False
        for category in CATEGORIES:
            group = groups[category]
            while positions[category] < len(group):
                owner = group[positions[category]]
                positions[category] += 1
                if owner.address not in seen:
                    chosen.append((category, owner))
                    seen.add(owner.address)
                    progressed = True
                    break
            if len(chosen) == count:
                break
        if not progressed:
            break
    return chosen


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path, help="Dune CSV to read once")
    parser.add_argument("--output", type=Path, required=True, help="shortlist CSV to create")
    parser.add_argument("--mint", default=YZY_MINT, help="exact token mint to include")
    parser.add_argument("--count", type=int, default=150)
    args = parser.parse_args()
    if args.count < 1:
        parser.error("--count must be positive")
    if args.source.resolve() == args.output.resolve():
        parser.error("source and output must be different files")
    owners, first_time, rows, matches = collect(args.source, args.mint)
    if not matches:
        parser.error("no rows matched the selected mint")
    selected = choose(owners, first_time, args.count)
    if args.output.exists():
        parser.error(f"output already exists: {args.output}")
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with args.output.open("x", newline="", encoding="utf-8") as stream:
        writer = csv.writer(stream)
        writer.writerow(("rank", "category", "owner_address", "seed_rows", "first_seen_utc",
                         "last_seen_utc", "received_source_amount", "sent_source_amount", "net_source_amount",
                         "usd_flow", "approx_counterparties", "example_tx_id"))
        for rank, (category, owner) in enumerate(selected, 1):
            writer.writerow((rank, category, owner.address, owner.rows,
                             utc(owner.first_seen), utc(owner.last_seen),
                             f"{owner.received:.8g}", f"{owner.sent:.8g}",
                             f"{owner.received - owner.sent:.8g}", f"{owner.usd_flow:.8g}",
                             approximate_peers(owner.peers), owner.example_tx_id))
    print(f"Read {rows:,} CSV rows; {matches:,} matched mint; {len(owners):,} owners; "
          f"wrote {len(selected)} to {args.output}", file=sys.stderr)
    if len(selected) < args.count:
        print(f"Only {len(selected)} eligible distinct owners were available.", file=sys.stderr)


if __name__ == "__main__":
    main()
