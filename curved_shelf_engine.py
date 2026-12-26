from itertools import product

def mod_inv(a, p):
    return pow(a % p, p - 2, p)

def gf_rref_rank_and_solve(rows, ncols, p, rhs=None):
    """Exact Gaussian elimination over GF(p). Returns (rank, pivots, solution_or_None)."""
    A = [list(r) + ([rhs[i] % p] if rhs is not None else []) for i, r in enumerate(rows)]
    m = len(A)
    pivots = []
    r = 0
    for c in range(ncols):
        if r >= m:
            break
        piv = next((i for i in range(r, m) if A[i][c] % p != 0), None)
        if piv is None:
            continue
        A[r], A[piv] = A[piv], A[r]
        inv = mod_inv(A[r][c], p)
        A[r] = [(val * inv) % p for val in A[r]]
        for i in range(m):
            if i != r and A[i][c] % p != 0:
                factor = A[i][c] % p
                A[i] = [(A[i][j] - factor * A[r][j]) % p for j in range(len(A[r]))]
        pivots.append(c)
        r += 1
    if rhs is None:
        return r, pivots, None
    # Check consistency
    for i in range(r, m):
        if A[i][ncols] % p != 0:
            return r, pivots, None
    sol = [0] * ncols
    for i, pc in enumerate(pivots):
        sol[pc] = A[i][ncols] % p
    return r, pivots, sol

def is_shelf(table):
    n = len(table)
    for x, y, z in product(range(n), repeat=3):
        xy, yz, xz = table[x][y], table[y][z], table[x][z]
        if table[x][yz] != table[xy][xz]:
            return False
    return True

def build_coboundaries(table, p):
    """Construct exact GF(p) matrices for delta_2: C^2 -> C^3 and delta_3: C^3 -> C^4."""
    n = len(table)
    idx2 = {(x, y): x * n + y for x, y in product(range(n), repeat=2)}
    idx3 = {(x, y, z): (x * n + y) * n + z for x, y, z in product(range(n), repeat=3)}

    d2 = []
    for x, y, z in product(range(n), repeat=3):
        row = [0] * (n * n)
        row[idx2[(y, z)]] = (row[idx2[(y, z)]] + 1) % p
        row[idx2[(x, table[y][z])]] = (row[idx2[(x, table[y][z])]] + 1) % p
        row[idx2[(x, z)]] = (row[idx2[(x, z)]] - 1) % p
        row[idx2[(table[x][y], table[x][z])]] = (row[idx2[(table[x][y], table[x][z])]] - 1) % p
        d2.append(row)

    d3 = []
    for x, y, z, w in product(range(n), repeat=4):
        row = [0] * (n * n * n)
        row[idx3[(y, z, w)]] = (row[idx3[(y, z, w)]] + 1) % p
        row[idx3[(x, table[y][z], table[y][w])]] = (row[idx3[(x, table[y][z], table[y][w])]] + 1) % p
        row[idx3[(x, y, w)]] = (row[idx3[(x, y, w)]] + 1) % p
        row[idx3[(x, y, table[z][w])]] = (row[idx3[(x, y, table[z][w])]] - 1) % p
        row[idx3[(x, z, w)]] = (row[idx3[(x, z, w)]] - 1) % p
        row[idx3[(table[x][y], table[x][z], table[x][w])]] = (
            row[idx3[(table[x][y], table[x][z], table[x][w])]] - 1
        ) % p
        d3.append(row)

    return d2, d3, idx2, idx3

def verify_delta3_delta2_zero(d2, d3, p):
    """Independent differential verifier that d3 @ d2 == 0 over GF(p)."""
    n3 = len(d2)
    n2 = len(d2[0])
    for row3 in d3:
        for c in range(n2):
            acc = sum(row3[k] * d2[k][c] for k in range(n3)) % p
            if acc != 0:
                return False
    return True

def analyze_curved_shelf(base_table, p, f_cocycle=None):
    assert is_shelf(base_table), "Base table is not a self-distributive shelf."
    n = len(base_table)
    d2, d3, idx2, idx3 = build_coboundaries(base_table, p)
    rank_d2, _, _ = gf_rref_rank_and_solve(d2, n * n, p)
    rank_d3, _, _ = gf_rref_rank_and_solve(d3, n * n * n, p)
    dim_ker_d3 = (n * n * n) - rank_d3
    dim_h3 = dim_ker_d3 - rank_d2
    complex_ok = verify_delta3_delta2_zero(d2, d3, p)

    cert = None
    if f_cocycle is not None:
        omega_vec = [f_cocycle(x, y, z) % p for x, y, z in product(range(n), repeat=3)]
        in_ker = all(sum(r[k] * omega_vec[k] for k in range(n**3)) % p == 0 for r in d3)
        neg_omega = [(-v) % p for v in omega_vec]
        _, _, alpha = gf_rref_rank_and_solve(d2, n * n, p, rhs=neg_omega)
        cert = {
            "in_ker_d3": in_ker,
            "straightenable": alpha is not None,
            "alpha_cochain": alpha,
        }
    return {
        "n": n,
        "p": p,
        "dim_ker_d3": dim_ker_d3,
        "dim_im_d2": rank_d2,
        "dim_H3_Bianchi": dim_h3,
        "d3_comp_d2_zero": complex_ok,
        "certificate": cert,
    }

# Worked run: cyclic rack (i ▷ j = (j + 1) mod 3) over GF(2)
cyclic_3 = [[(j + 1) % 3 for j in range(3)] for _ in range(3)]
f_witness = lambda i, j: 1 if (i == 0 and j == 0) else 0
omega_witness = lambda x, y, z: (
    f_witness(y, z) + f_witness(x, cyclic_3[y][z])
    - f_witness(x, z) - f_witness(cyclic_3[x][y], cyclic_3[x][z])
) % 2
res = analyze_curved_shelf(cyclic_3, p=2, f_cocycle=omega_witness)
print(res)


if __name__ == "__main__" and False:  # appended sweep marker
    pass

def sweep_bianchi(ns=(3, 4, 5), ps=(2, 3, 5)):
    print(f"{'n':>3} {'p':>3} {'ker_d3':>8} {'im_d2':>7} {'H3':>5} {'d3d2=0':>8}")
    print("-" * 40)
    for n in ns:
        table = [[(y + 1) % n for y in range(n)] for _ in range(n)]
        if not is_shelf(table):
            print(f"{n:>3}  -- base table not a shelf")
            continue
        for prime in ps:
            r = analyze_curved_shelf(table, p=prime, f_cocycle=lambda *args: 0)
            print(
                f"{n:>3} {prime:>3} {r['dim_ker_d3']:>8} {r['dim_im_d2']:>7} "
                f"{r['dim_H3_Bianchi']:>5} {str(r['d3_comp_d2_zero']):>8}"
            )

if __name__ == "__main__":
    sweep_bianchi()
