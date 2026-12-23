#!/usr/bin/env python3
"""Bounded reduction certificates for the {0,1,~,@} term-rewriting system.

Explores every one-step reduct by BFS, cross-checks with a DFS oracle, and
reports the normal forms (sinks). If the depth bound cuts off exploration the
certificate says INCOMPLETE_FRONTIER instead of claiming a verdict.
"""

from __future__ import annotations

from collections import deque
from dataclasses import dataclass
from typing import Dict, FrozenSet, List, Set, Tuple


@dataclass(frozen=True)
class Term:
    op: str
    args: Tuple["Term", ...]

    def __str__(self) -> str:
        if not self.args:
            return self.op
        if len(self.args) == 1:
            return f"{self.op}({self.args[0]})"
        return f"({self.args[0]} {self.op} {self.args[1]})"

    def size(self) -> int:
        return 1 + sum(a.size() for a in self.args)


class ParseError(ValueError):
    pass


def parse_term(src: str) -> Term:
    tokens: List[str] = []
    i = 0
    s = src.strip()
    while i < len(s):
        ch = s[i]
        if ch.isspace():
            i += 1
        elif ch in ("(", ")", "~", "@", "0", "1"):
            tokens.append(ch)
            i += 1
        else:
            raise ParseError(f"Unexpected character {ch!r} at {i}")

    pos = 0

    def parse_expr() -> Term:
        nonlocal pos
        if pos >= len(tokens):
            raise ParseError("Unexpected end of input")
        tok = tokens[pos]
        if tok in ("0", "1"):
            pos += 1
            return Term(tok, ())
        if tok == "(":
            pos += 1
            left = parse_expr()
            if pos >= len(tokens) or tokens[pos] not in ("~", "@"):
                raise ParseError("Expected operator '~' or '@'")
            op = tokens[pos]
            pos += 1
            right = parse_expr()
            if pos >= len(tokens) or tokens[pos] != ")":
                raise ParseError("Expected ')'")
            pos += 1
            return Term(op, (left, right))
        raise ParseError(f"Unexpected token {tok!r}")

    node = parse_expr()
    if pos != len(tokens):
        raise ParseError("Trailing tokens")
    return node


def optimize_ast(t: Term) -> Term:
    """Exact structural pre-pass: collapse closed (1 @ 1) -> 0 and unit '~'."""
    if not t.args:
        return t
    a, b = optimize_ast(t.args[0]), optimize_ast(t.args[1])
    if t.op == "@" and a == Term("1", ()) and b == Term("1", ()):
        return Term("0", ())
    if t.op == "~":
        if a == b:
            return Term("0", ())
        if b == Term("0", ()):
            return a
        if a == Term("0", ()):
            return b
    return Term(t.op, (a, b))


def step_rules(t: Term) -> List[Tuple[str, Term]]:
    """Return all one-step (rule_name, reduct) pairs."""
    out: List[Tuple[str, Term]] = []

    # Root rules
    if t.op == "~":
        a, b = t.args
        if a == b:
            out.append(("R1_idempotent_zero", Term("0", ())))
        if b == Term("0", ()):
            out.append(("R2_unit_right", a))
        if a == Term("0", ()):
            out.append(("R2_unit_left", b))
    elif t.op == "@":
        a, b = t.args
        if a == Term("1", ()) and b == Term("1", ()):
            out.append(("R4_twist_collapse", Term("0", ())))
        if a.op == "@":
            x, y = a.args
            z = b
            out.append(("R3_right_drift", Term("@", (x, Term("@", (y, z))))))

    # Congruence steps
    if len(t.args) == 2:
        a, b = t.args
        for rule, ra in step_rules(a):
            out.append((f"cong_L:{rule}", Term(t.op, (ra, b))))
        for rule, rb in step_rules(b):
            out.append((f"cong_R:{rule}", Term(t.op, (a, rb))))

    return out


def bfs_reducts(
    start: Term, max_steps: int = 32
) -> Tuple[Set[Term], List[Tuple[Term, str, Term]], bool]:
    """Return (reachable terms, edges, truncated).

    truncated is True when some term at the depth bound still had reducts, so
    the reachable set (and any sink list derived from it) is incomplete.
    """
    visited: Set[Term] = {start}
    edges: List[Tuple[Term, str, Term]] = []
    truncated = False
    q: deque[Tuple[Term, int]] = deque([(start, 0)])
    while q:
        cur, depth = q.popleft()
        steps = step_rules(cur)
        if depth >= max_steps:
            if steps:
                truncated = True
            continue
        for rule, nxt in steps:
            edges.append((cur, rule, nxt))
            if nxt not in visited:
                visited.add(nxt)
                q.append((nxt, depth + 1))
    return visited, edges, truncated


def dfs_reducts(start: Term, max_depth: int = 6) -> FrozenSet[Term]:
    """Independent oracle for differential comparison on small depth."""
    seen: Set[Term] = set()

    def go(cur: Term, d: int) -> None:
        seen.add(cur)
        if d >= max_depth:
            return
        for _, nxt in step_rules(cur):
            if nxt not in seen:
                go(nxt, d + 1)

    go(start, 0)
    return frozenset(seen)


def certify_term(expr: str, max_steps: int = 24) -> Dict[str, object]:
    root = parse_term(expr)
    opt = optimize_ast(root)
    bfs_set, edges, truncated = bfs_reducts(root, max_steps=max_steps)
    dfs_set = dfs_reducts(root, max_depth=min(6, max_steps))

    # Differential check on shared reachable subset
    oracle_mismatch = not dfs_set.issubset(bfs_set)

    # Sinks are true normal forms: terms with no reduct at all. Unexpanded
    # frontier terms at the depth bound are not sinks.
    sinks = sorted((t for t in bfs_set if not step_rules(t)), key=str)

    if oracle_mismatch:
        status = "ORACLE_MISMATCH"
    elif truncated:
        status = "INCOMPLETE_FRONTIER"
    elif len(sinks) <= 1 and len(bfs_set) > 0:
        status = "CERTIFIED_JOINABLE_FRONTIER"
    else:
        status = "CERTIFIED_DIVERGENT"

    cert = {
        "input": expr,
        "parsed": str(root),
        "optimized": str(opt),
        "status": status,
        "reachable_count": len(bfs_set),
        "edge_count": len(edges),
        "sinks": [str(s) for s in sinks],
        "oracle_mismatch": oracle_mismatch,
        "truncated": truncated,
        "max_steps": max_steps,
    }
    if not verify_certificate(cert):
        raise RuntimeError(f"Certificate self-check failed: {cert}")
    return cert


def verify_certificate(cert: Dict[str, object]) -> bool:
    status = cert["status"]
    sinks = cert["sinks"]
    if cert["oracle_mismatch"]:
        return status == "ORACLE_MISMATCH"
    if cert.get("truncated"):
        return status == "INCOMPLETE_FRONTIER"
    if status == "CERTIFIED_JOINABLE_FRONTIER":
        return isinstance(sinks, list) and len(sinks) <= 1
    if status == "CERTIFIED_DIVERGENT":
        return isinstance(sinks, list) and len(sinks) > 1
    return False


if __name__ == "__main__":
    samples = [
        "((1 @ 1) ~ (1 @ 1))",
        "((1 @ 1) @ 0)",
        "((0 ~ 1) ~ (0 ~ 1))",
    ]
    for s in samples:
        print(certify_term(s))
