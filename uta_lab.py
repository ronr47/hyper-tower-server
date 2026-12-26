#!/usr/bin/env python3
# -*- coding: utf-8 -*-
from __future__ import annotations

import hashlib
import itertools
import json
import sys
from dataclasses import dataclass
from typing import Callable, Dict, List, Optional, Tuple, Union

INF = float("inf")


@dataclass(frozen=True)
class LaurentSeries:
    '''Exact element of F_p((t)) represented as sparse valuation -> coeff mod p.'''

    terms: Tuple[Tuple[int, int], ...]
    p: int

    @staticmethod
    def from_dict(d: Dict[int, int], p: int) -> "LaurentSeries":
        cleaned = sorted((k, v % p) for k, v in d.items() if (v % p) != 0)
        return LaurentSeries(tuple(cleaned), p)

    @staticmethod
    def zero(p: int) -> "LaurentSeries":
        return LaurentSeries((), p)

    @staticmethod
    def monomial(val: int, coeff: int, p: int) -> "LaurentSeries":
        c = coeff % p
        return LaurentSeries(((val, c),) if c != 0 else (), p)

    def is_zero(self) -> bool:
        return len(self.terms) == 0

    def val(self) -> Union[int, float]:
        return INF if not self.terms else self.terms[0][0]

    def __add__(self, other: "LaurentSeries") -> "LaurentSeries":
        assert self.p == other.p
        acc: Dict[int, int] = dict(self.terms)
        for k, v in other.terms:
            acc[k] = (acc.get(k, 0) + v) % self.p
        return LaurentSeries.from_dict(acc, self.p)

    def __sub__(self, other: "LaurentSeries") -> "LaurentSeries":
        assert self.p == other.p
        acc: Dict[int, int] = dict(self.terms)
        for k, v in other.terms:
            acc[k] = (acc.get(k, 0) - v) % self.p
        return LaurentSeries.from_dict(acc, self.p)

    def __mul__(self, other: "LaurentSeries") -> "LaurentSeries":
        assert self.p == other.p
        if self.is_zero() or other.is_zero():
            return LaurentSeries.zero(self.p)
        acc: Dict[int, int] = {}
        for k1, v1 in self.terms:
            for k2, v2 in other.terms:
                acc[k1 + k2] = (acc.get(k1 + k2, 0) + v1 * v2) % self.p
        return LaurentSeries.from_dict(acc, self.p)

    def shift(self, k: int) -> "LaurentSeries":
        if self.is_zero():
            return self
        return LaurentSeries(tuple((v+ k, c) for v, c in self.terms), self.p)

    def frobenius(self, r: int) -> "LaurentSeries":
        if r == 0 or self.is_zero():
            return self
        power = self.p ** r
        return LaurentSeries(tuple((v * power, c) for v, c in self.terms), self.p)

    def __repr__(self) -> str:
        if not self.terms:
            return "0"
        parts = []
        for v, c in self.terms:
            c_str = "" if (c == 1 and v != 0) else str(c)
            t_str = "" if v == 0 else ("t" if v == 1 else f"t^{v}")
            parts.append(f"{c_str}{t_str}")
        return " + ".join(parts)


@dataclass(frozen=True)
class Vec2:
    """Carrier element in F_p((t))^2 with ultrametric norm ||(x,y)|| = min(v(x), v(y))."""

    x: LaurentSeries
    y: LaurentSeries

    def norm(self) -> Union[int, float]:
        return min(self.x.val(), self.y.val())

    def is_zero(self) -> bool:
        return self.x.is_zero() and self.y.is_zero()

    def scale(self, lam: LaurentSeries) -> "Vec2":
        return Vec2(lam * self.x, lam * self.y)

    def __add__(self, other: "Vec2") -> "Vec2":
        return Vec2(self.x + other.x, self.y + other.y)

    def __repr__(self) -> str:
        return f"({self.x}, {self.y})"


@dataclass(frozen=True)
class Undefined:
    reason: str


Result = Union[Vec2, Undefined]


class UTAAlgebra:
    '''Ultrametric Threshold Algebra over F_p((t))^2.'''

    def __init__(
        self,
        p: int,
        tau: int,
        delta: int,
        r: int,
        op_fn: Callable[[Vec2, Vec2], Vec2],
        name: str = "UTA",
    ) -> None:
        self.p = p
        self.tau = tau
        self.delta = delta
        self.r = r
        self.op_fn = op_fn
        self.name = name

    def star(self, a: Vec2, b: Vec2) -> Result:
        na, nb = a.norm(), b.norm()
        if na + nb < self.tau:
            return Undefined(f"threshold_fail: {na}+{nb} < {self.tau}")
        return self.op_fn(a, b)

    def verify_axioms_on_pair(self, a: Vec2, b: Vec2, lam: LaurentSeries) -> Dict[str, bool]:
        res = self.star(a, b)
        na, nb = a.norm(), b.norm()
        tg_ok = (na + nb >= self.tau) == (not isinstance(res, Undefined))
        if isinstance(res, Undefined):
            return {"TG": tg_ok, "UC": True, "FS": True}

        uc_ok = res.norm() >= (na + nb - self.tau + self.delta)

        la, lb = a.scale(lam), b.scale(lam)
        res_scaled = self.star(la, lb)
        if isinstance(res_scaled, Undefined):
            fs_ok = True
        else:
            expected = res.scale(lam.frobenius(self.r))
            fs_ok = res_scaled == expected

        return {"TG": tg_ok, "UC": uc_ok, "FS": fs_ok}


@dataclass(frozen=True)
class VarNode:
    name: str


@dataclass(frozen=True)
class AddNode:
    left: "AST"
    right: "AST"


@dataclass(frozen=True)
class StarNode:
    left: "AST"
    right: "AST"


AST = Union[VarNode, AddNode, StarNode]


def parse_expr(src: str) -> AST:
    tokens = [
        tok
        for tok in src.replace("(", " ( ")
        .replace(")", " ) ")
        .replace("+", " + ")
        .replace("*", " * ")
        .split()
    ]
    pos = 0

    def parse_add() -> AST:
        nonlocal pos
        node = parse_mul()
        while pos < len(tokens) and tokens[pos] == "+":
            pos += 1
            node = AddNode(node, parse_mul())
        return node

    def parse_mul() -> AST:
        nonlocal pos
        node = parse_atom()
        while pos < len(tokens) and tokens[pos] == "*":
            pos += 1
            node = StarNode(node, parse_atom())
        return node

    def parse_atom() -> AST:
        nonlocal pos
        if pos >= len(tokens):
            raise SyntaxError("Unexpected EOF")
        tok = tokens[pos]
        if tok == "(":
            pos += 1
            node = parse_add()
            if pos >= len(tokens) or tokens[pos] != ")":
                raise SyntaxError("Missing ')'")
            pos += 1
            return node
        if tok.isalnum():
            pos += 1
            return VarNode(tok)
        raise SyntaxError(f"Invalid token: {tok}")

    ast = parse_add()
    if pos != len(tokens):
        raise SyntaxError(f"Trailing tokens: {tokens[pos:]}")
    return ast


def eval_ast(ast: AST, alg: UTAAlgebra, env: Dict[str, Vec2]) -> Result:
    if isinstance(ast, VarNode):
        return env[ast.name]
    if isinstance(ast, AddNode):
        l = eval_ast(ast.left, alg, env)
        if isinstance(l, Undefined):
            return l
        r = eval_ast(ast.right, alg, env)
        if isinstance(r, Undefined):
            return r
        return l + r
    if isinstance(ast, StarNode):
        l = eval_ast(ast.left, alg, env)
        if isinstance(l, Undefined):
            return l
        r = eval_ast(ast.right, alg, env)
        if isinstance(r, Undefined):
            return r
        return alg.star(l, r)
    raise TypeError(f"Unknown AST node: {ast}")


def enumerate_carrier(p: int, min_v: int, max_v: int) -> List[Vec2]:
    '''Enumerate all Vec2 elements with valuations in [min_v, max_v] + {0}.'''
    exps = list(range(min_v, max_v + 1))
    series_list: List[LaurentSeries] = []
    for coeffs in itertools.product(range(p), repeat=len(exps)):
        d = {e: c for e, c in zip(exps, coeffs) if c != 0}
        series_list.append(LaurentSeries.from_dict(d, p))
    return [Vec2(x, y) for x in series_list for y in series_list]


def certify_and_falsify(alg: UTAAlgebra, max_v: int = 3) -> Dict[str, object]:
    carrier = enumerate_carrier(alg.p, 1, max_v)
    lam = LaurentSeries.monomial(1, 1, alg.p)
    axiom_failures = []
    non_assoc_witnesses = []
    partial_domain_witnesses = []

    for a, b in itertools.product(carrier, repeat=2):
        checks = alg.verify_axioms_on_pair(a, b, lam)
        if not all(checks.values()):
            axiom_failures.append((str(a), str(b), checks))
        res = alg.star(a, b)
        if isinstance(res, Undefined) and not a.is_zero() and not b.is_zero():
            if len(partial_domain_witnesses) < 3:
                partial_domain_witnesses.append((str(a), str(b), res.reason))

    ast_lhs = parse_expr("(a * b) * c")
    ast_rhs = parse_expr("a * (b * c)")
    for a, b, c in itertools.product(carrier, repeat=3):
        lhs = eval_ast(ast_lhs, alg, {"a": a, "b": b, "c": c})
        rhs = eval_ast(ast_rhs, alg, {"a": a, "b": b, "c": c})
        if lhs != rhs:
            non_assoc_witnesses.append(
                {
                    "a": str(a),
                    "b": str(b),
                    "c": str(c),
                    "lhs": str(lhs),
                    "rhs": str(rhs),
                }
            )
            if len(non_assoc_witnesses) >= 3:
                break

    payload: Dict[str, object] = {
        "algebra": alg.name,
        "p": alg.p,
        "tau": alg.tau,
        "delta": alg.delta,
        "r": alg.r,
        "carrier_tested": len(carrier),
        "pairs_tested": len(carrier) ** 2,
        "axiom_failures": len(axiom_failures),
        "sample_undefined": partial_domain_witnesses,
        "non_associative_witnesses": non_assoc_witnesses,
    }
    digest = hashlib.sha256(json.dumps(payload, sort_keys=True).encode()).hexdigest()
    payload["certificate_sha256"] = digest
    return payload


def independent_dense_bit_oracle(
    u_x: int, u_y: int, v_x: int, v_y: int
) -> Optional[Tuple[int, int]]:
    '''Independent bit-mask polynomial arithmetic over F_2((t)) for valuations >= 1.'''

    def val_bits(bits: int) -> Union[int, float]:
        if bits == 0:
            return INF
        return (bits & -bits).bit_length() - 1

    def mul_bits(a: int, b: int) -> int:
        res = 0
        while b:
            lsb = b & -b
            res ^= a << (lsb.bit_length() - 1)
            b ^= lsb
        return res

    nu = min(val_bits(u_x), val_bits(u_y))
    nv = min(val_bits(v_x), val_bits(v_y))
    if nu + nv < 3:
        return None
    c1 = mul_bits(u_x, v_y) >> 2
    c2 = (mul_bits(u_x, v_y) ^ mul_bits(u_y, v_x)) >> 2
    return (c1, c2)


def run_adversarial_suite() -> Dict[str, object]:
    def model_star(u: Vec2, v: Vec2) -> Vec2:
        return Vec2((u.x * v.y).shift(-2), ((u.x * v.y) + (u.y * v.x)).shift(-2))

    alg = UTAAlgebra(p=2, tau=3, delta=1, r=1, op_fn=model_star)

    carrier = enumerate_carrier(2, 1, 2)
    oracle_diffs = 0
    for u, v in itertools.product(carrier, repeat=2):
        s_res = alg.star(u, v)
        ux = sum(1 << e for e, _ in u.x.terms)
        uy = sum(1 << e for e, _ in u.y.terms)
        vx = sum(1 << e for e, _ in v.x.terms)
        vy = sum(1 << e for e, _ in v.y.terms)
        b_res = independent_dense_bit_oracle(ux, uy, vx, vy)
        if isinstance(s_res, Undefined):
            if b_res is not None:
                oracle_diffs += 1
        else:
            sx = sum(1 << e for e, _ in s_res.x.terms)
            sy = sum(1 << e for e, _ in s_res.y.terms)
            if b_res != (sx, sy):
                oracle_diffs += 1

    t3 = LaurentSeries.monomial(3, 1, 2)
    z = LaurentSeries.zero(2)
    a, b, c = Vec2(t3, z), Vec2(z, t3), Vec2(t3, z)
    f1_lhs = eval_ast(parse_expr("(a * b) * c"), alg, {"a": a, "b": b, "c": c})
    f1_rhs = eval_ast(parse_expr("a * (b * c)"), alg, {"a": a, "b": b, "c": c})
    f1_killed = f1_lhs != f1_rhs

    t2 = LaurentSeries.monomial(2, 1, 2)
    x = Vec2(t2, t2)
    xx_in_A = alg.star(x, x)
    f2_killed_mod_t3 = xx_in_A != Vec2(z, z)

    return {
        "differential_oracle_mismatches": oracle_diffs,
        "conjecture_F1_killed": f1_killed,
        "F1_counterexample": {"lhs": str(f1_lhs), "rhs": str(f1_rhs)},
        "conjecture_F2_killed_at_mod_t3": f2_killed_mod_t3,
        "F2_witness_in_A": str(xx_in_A),
    }


def main() -> int:
    def model_star(u: Vec2, v: Vec2) -> Vec2:
        c1 = (u.x * v.y).shift(-2)
        c2 = ((u.x * v.y) + (u.y * v.x)).shift(-2)
        return Vec2(c1, c2)

    alg = UTAAlgebra(p=2, tau=3, delta=1, r=1, op_fn=model_star, name="F2((t))^2_SkewUTA")
    cert = certify_and_falsify(alg, max_v=3)
    adv = run_adversarial_suite()
    assert cert["axiom_failures"] == 0, f"axiom failures: {cert['axiom_failures']}"
    assert adv["differential_oracle_mismatches"] == 0, "oracle mismatch"
    assert adv["conjecture_F1_killed"] is True
    assert adv["conjecture_F2_killed_at_mod_t3"] is True
    print(json.dumps({"certificate": cert, "adversarial": adv}, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
