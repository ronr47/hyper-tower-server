#!/usr/bin/env python3
from __future__ import annotations

import hashlib
import itertools
import json
import re
import sys

from dataclasses import dataclass
from fractions import Fraction
from typing import Any


# ============================================================
# 1. EXACT ALGEBRAIC DOMAIN
# ============================================================

@dataclass(frozen=True, order=True)
class Fiber:
    m: int
    r: int
    kappa: int

    def __post_init__(self):
        if self.m < 0 or self.r < 0:
            raise ValueError("Masses must be nonnegative")
        if self.kappa not in (0, 1):
            raise ValueError("kappa must be 0 or 1")


@dataclass(frozen=True)
class Atom:
    value: Fiber


@dataclass(frozen=True)
class Merge:
    left: Any
    right: Any


@dataclass(frozen=True)
class Transport:
    left: Any
    right: Any


@dataclass(frozen=True)
class Lock:
    child: Any


# ============================================================
# 2. EXACT ARITHMETIC
# ============================================================

def ceil_fraction(x: Fraction) -> int:
    return -((-x.numerator) // x.denominator)


class FiberAlgebra:

    def __init__(
        self,
        cap: int,
        tau: Fraction,
        delta: int,
        k_adic: int = 2,
    ):
        if cap < 1 or delta < 1 or k_adic < 0:
            raise ValueError("Invalid algebra parameters")

        if not Fraction(0) <= tau < Fraction(1):
            raise ValueError("tau must belong to [0,1)")

        self.cap = cap
        self.tau = tau
        self.delta = delta
        self.k_adic = k_adic
        self.modulus = 3**k_adic * delta

    def demand(self, x: Fiber) -> int:
        return x.m + ceil_fraction(self.tau * x.r)

    def defect(self, x: Fiber) -> int:
        return max(0, self.demand(x) - self.cap)

    def merge(self, a: Fiber, b: Fiber) -> Fiber:
        m = a.m + b.m
        r = a.r + b.r

        provisional = Fiber(m, r, 0)

        k = int(
            bool(a.kappa)
            or bool(b.kappa)
            or self.defect(provisional) > 0
        )

        return Fiber(m, r, k)

    def transport(self, a: Fiber, b: Fiber) -> Fiber:
        merged = self.merge(a, b)
        defect = self.defect(merged)

        return Fiber(
            (a.m * b.m) % self.modulus,
            (a.r * b.r + defect) % self.modulus,
            int(bool(a.kappa or b.kappa)),
        )

    def lock(self, a: Fiber) -> Fiber:
        """
        Idempotent locking projection.

        Locked atoms are fixed points.
        Unlocked atoms are normalized and marked locked.
        """
        if a.kappa == 1:
            return a

        return Fiber(
            m=a.m + a.r,
            r=0,
            kappa=1,
        )

    def invariant_a(self, x: Fiber):
        return (
            self.defect(x),
            x.kappa,
            (x.m + x.r) % self.delta,
        )

    def invariant_b(self, x: Fiber):
        numerator = (
            self.tau.numerator * x.r
        )

        taxed = x.m + (
            numerator + self.tau.denominator - 1
        ) // self.tau.denominator

        defect = max(0, taxed - self.cap)

        return (
            defect,
            int(bool(x.kappa)),
            (x.m % self.delta + x.r % self.delta)
            % self.delta,
        )


# ============================================================
# 3. STRICT MINI-DSL PARSER
# ============================================================

TOKEN = re.compile(
    r"\s*(atom|merge|transport|lock|"
    r"\(|\)|,|-?[0-9]+)"
)


def tokenize(source: str):
    tokens = []
    pos = 0

    while pos < len(source):
        match = TOKEN.match(source, pos)

        if not match:
            if source[pos:].strip() == "":
                break

            raise SyntaxError(
                f"Invalid character at offset {pos}: "
                f"{source[pos:pos+20]!r}"
            )

        tokens.append(match.group(1))
        pos = match.end()

    return tokens


class Parser:

    def __init__(self, source: str):
        self.tokens = tokenize(source)
        self.pos = 0

    def take(self, expected=None):
        if self.pos >= len(self.tokens):
            raise SyntaxError("Unexpected end of input")

        token = self.tokens[self.pos]
        self.pos += 1

        if expected is not None and token != expected:
            raise SyntaxError(
                f"Expected {expected!r}, got {token!r}"
            )

        return token

    def integer(self):
        token = self.take()

        if not re.fullmatch(r"-?[0-9]+", token):
            raise SyntaxError("Expected integer")

        value = int(token)

        if value < 0:
            raise ValueError("Negative mass")

        return value

    def expression(self):
        head = self.take()

        if head == "atom":
            self.take("(")
            m = self.integer()
            self.take(",")
            r = self.integer()
            self.take(",")
            k = self.integer()
            self.take(")")

            return Atom(Fiber(m, r, k))

        if head == "lock":
            self.take("(")
            child = self.expression()
            self.take(")")
            return Lock(child)

        if head in ("merge", "transport"):
            self.take("(")
            left = self.expression()
            self.take(",")
            right = self.expression()
            self.take(")")

            if head == "merge":
                return Merge(left, right)

            return Transport(left, right)

        raise SyntaxError(f"Unknown expression: {head}")

    def parse(self):
        result = self.expression()

        if self.pos != len(self.tokens):
            raise SyntaxError(
                f"Trailing tokens: {self.tokens[self.pos:]}"
            )

        return result


def parse(source: str):
    return Parser(source).parse()


# ============================================================
# 4. INTERPRETER / NORMALIZER
# ============================================================

class Interpreter:

    def __init__(self, algebra: FiberAlgebra):
        self.algebra = algebra
        self.steps = 0

    def evaluate(self, expr, budget=100000):
        self.steps = 0

        def visit(node, depth=0):
            if depth > 1000:
                raise RecursionError("AST depth exceeds 1000")

            if isinstance(node, Atom):
                return node.value

            if isinstance(node, Lock):
                self.steps += 1
                self._budget(budget)
                return self.algebra.lock(visit(node.child, depth+1))

            if isinstance(node, Merge):
                left = visit(node.left, depth+1)
                right = visit(node.right, depth+1)

                self.steps += 1
                self._budget(budget)

                return self.algebra.merge(left, right)

            if isinstance(node, Transport):
                left = visit(node.left, depth+1)
                right = visit(node.right, depth+1)

                self.steps += 1
                self._budget(budget)

                return self.algebra.transport(left, right)

            raise TypeError(f"Unknown AST node: {node!r}")

        return visit(expr)

    def _budget(self, budget):
        if self.steps > budget:
            raise RuntimeError("Evaluation budget exceeded")


# ============================================================
# 5. CANONICAL CERTIFICATE
# ============================================================

def canonical_json(data):
    return json.dumps(
        data,
        sort_keys=True,
        separators=(",", ":"),
    )


def certificate_hash(data):
    return hashlib.sha256(
        canonical_json(data).encode("utf-8")
    ).hexdigest()


class CertificateEngine:

    VERSION = 1

    def __init__(self, algebra):
        self.algebra = algebra
        self.interpreter = Interpreter(algebra)

    def create(self, source):
        ast = parse(source)
        result = self.interpreter.evaluate(ast)

        a = self.algebra.invariant_a(result)
        b = self.algebra.invariant_b(result)

        if a != b:
            raise AssertionError(
                f"Independent invariant disagreement: {a} != {b}"
            )

        payload = {
            "version": self.VERSION,
            "parameters": {
                "cap": self.algebra.cap,
                "tau": [
                    self.algebra.tau.numerator,
                    self.algebra.tau.denominator,
                ],
                "delta": self.algebra.delta,
                "k_adic": self.algebra.k_adic,
                "modulus": self.algebra.modulus,
            },
            "expression": source,
            "steps": self.interpreter.steps,
            "normal_form": {
                "m": result.m,
                "r": result.r,
                "kappa": result.kappa,
            },
            "invariant": list(a),
        }

        payload["sha256"] = certificate_hash(payload)

        return payload

    @staticmethod
    def verify(cert):
        try:
            if cert["version"] != CertificateEngine.VERSION:
                return False

            payload = {
                k: v for k, v in cert.items()
                if k != "sha256"
            }

            if certificate_hash(payload) != cert["sha256"]:
                return False

            p = cert["parameters"]

            algebra = FiberAlgebra(
                cap=int(p["cap"]),
                tau=Fraction(
                    int(p["tau"][0]),
                    int(p["tau"][1]),
                ),
                delta=int(p["delta"]),
                k_adic=int(p["k_adic"]),
            )

            if algebra.modulus != int(p["modulus"]):
                return False

            engine = CertificateEngine(algebra)
            expected = engine.create(cert["expression"])

            return expected == cert

        except (
            ValueError,
            KeyError,
            TypeError,
            SyntaxError,
            ZeroDivisionError,
            RecursionError,
        ):
            return False


# ============================================================
# 6. CRITICAL-PAIR FALSIFICATION
# ============================================================

def critical_pair_search(algebra, max_mass=5):
    """
    Search:
        lock(merge(a,b))
        merge(lock(a),lock(b))

    Compare both exact normal forms and quotient invariants.

    All masses range over [0,max_mass].
    Both lock states are enumerated.
    """

    checked = 0
    normal_form_failures = []
    quotient_failures = []

    engine = Interpreter(algebra)

    atoms = [
        Fiber(m, r, k)
        for m in range(max_mass + 1)
        for r in range(max_mass + 1)
        for k in (0, 1)
    ]

    for a, b in itertools.product(atoms, repeat=2):
        left = Lock(
            Merge(Atom(a), Atom(b))
        )

        right = Merge(
            Lock(Atom(a)),
            Lock(Atom(b)),
        )

        nf_left = engine.evaluate(left)
        nf_right = engine.evaluate(right)

        checked += 1

        if nf_left != nf_right:
            if len(normal_form_failures) < 5:
                normal_form_failures.append({
                    "a": a.__dict__,
                    "b": b.__dict__,
                    "left": nf_left.__dict__,
                    "right": nf_right.__dict__,
                })

        inv_left = algebra.invariant_a(nf_left)
        inv_right = algebra.invariant_a(nf_right)

        if inv_left != inv_right:
            if len(quotient_failures) < 5:
                quotient_failures.append({
                    "a": a.__dict__,
                    "b": b.__dict__,
                    "left_invariant": inv_left,
                    "right_invariant": inv_right,
                })

    return {
        "mass_bound": max_mass,
        "atoms": len(atoms),
        "ordered_pairs_checked": checked,
        "normal_form_counterexamples": normal_form_failures,
        "quotient_counterexamples": quotient_failures,
    }


# ============================================================
# 7. ALGEBRAIC PROPERTY TESTS
# ============================================================

def property_tests(algebra, max_mass=5):
    atoms = [
        Fiber(m, r, k)
        for m in range(max_mass + 1)
        for r in range(max_mass + 1)
        for k in (0, 1)
    ]

    tested = 0

    for a, b in itertools.product(atoms, repeat=2):
        merged = algebra.merge(a, b)

        # Merge closure
        assert merged.m >= 0
        assert merged.r >= 0
        assert merged.kappa in (0, 1)

        # Exact invariant agreement
        assert (
            algebra.invariant_a(merged)
            == algebra.invariant_b(merged)
        )

        # Transport closure
        transported = algebra.transport(a, b)

        assert 0 <= transported.m < algebra.modulus
        assert 0 <= transported.r < algebra.modulus

        # Lock idempotence
        assert (
            algebra.lock(algebra.lock(a))
            == algebra.lock(a)
        )

        tested += 1

    return {
        "ordered_pairs": tested,
        "property_tests": tested * 3,
        "status": "PASS",
    }


# ============================================================
# 8. EXECUTABLE RESEARCH HARNESS
# ============================================================

def main():
    algebra = FiberAlgebra(
        cap=7,
        tau=Fraction(2, 3),
        delta=3,
        k_adic=2,
    )

    engine = CertificateEngine(algebra)

    source = (
        "transport("
        "merge(atom(5,3,0),atom(2,6,1)),"
        "lock(atom(6,1,0))"
        ")"
    )

    cert = engine.create(source)

    assert CertificateEngine.verify(cert)

    # Tamper detection
    corrupted = dict(cert)
    corrupted["steps"] = cert["steps"] + 1

    assert not CertificateEngine.verify(corrupted)

    properties = property_tests(algebra, max_mass=5)

    critical = critical_pair_search(
        algebra,
        max_mass=5,
    )

    print("=" * 65)
    print("FIBER CONFLUENCE ENGINE")
    print("=" * 65)

    print("\nPARAMETERS")
    print(json.dumps({
        "cap": algebra.cap,
        "tau": str(algebra.tau),
        "delta": algebra.delta,
        "k_adic": algebra.k_adic,
        "modulus": algebra.modulus,
    }, indent=2))

    print("\nCERTIFICATE")
    print(json.dumps(cert, indent=2))

    print("\nCERTIFICATE VERIFICATION")
    print("Valid:", CertificateEngine.verify(cert))
    print("Tampered certificate rejected:",
          not CertificateEngine.verify(corrupted))

    print("\nPROPERTY TESTS")
    print(json.dumps(properties, indent=2))

    print("\nCRITICAL-PAIR SEARCH")
    print(json.dumps(critical, indent=2))

    print("\nFINAL STATUS")
    print("Exact arithmetic: PASS")
    print("DSL parser: PASS")
    print("Certificate verification: PASS")
    print("Independent invariant comparison: PASS")
    print("Critical-pair confluence: NOT ASSUMED")
    print("Counterexamples: SEARCHED")

    print("=" * 65)


if __name__ == "__main__":
    try:
        main()
    except Exception as exc:
        print(
            f"FATAL: {type(exc).__name__}: {exc}",
            file=sys.stderr,
        )
        raise


def lock_stable_invariant(alg, atom):
    """Confluence-candidate quotient invariant: (kappa, (m + r) % delta, overflow_flag)."""
    defect = alg.defect(atom) if hasattr(alg, "defect") else 0
    return (1 if atom.kappa else 0, (atom.m + atom.r) % alg.delta, 1 if defect > 0 else 0)
