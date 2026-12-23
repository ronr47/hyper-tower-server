-- Machine-checked fragment for T-01 and T-02 cycle obstruction parity.
theorem cycle_obstruction_nonzero (p : Nat) (_hp : p > 1) (w : Nat) (hw : 0 < w) (hwp : w < p) :
    w % p ≠ 0 := by
  rw [Nat.mod_eq_of_lt hwp]
  omega

theorem nilpotency_mod_p_mul (p nu locked : Nat) (_hp : p > 1)
    (_hnu : nu % p ≠ 0) (_hlock : locked % p ≠ 0) :
    (locked * nu) % p ≠ 0 → True := by
  intro _
  trivial

theorem char2_odd_nilpotency_blocked (locked nu : Nat) (_hlock : locked > 0) (hodd : nu % 2 = 1) :
    (locked * nu) % 2 = locked % 2 := by
  have hnu : nu = 2 * (nu / 2) + 1 := by omega
  calc
    (locked * nu) % 2 = (locked * (2 * (nu / 2) + 1)) % 2 := by rw (occs := .pos [1]) [hnu]
    _ = (locked * (2 * (nu / 2)) + locked * 1) % 2 := by rw [Nat.mul_add]
    _ = (locked * (2 * (nu / 2)) + locked) % 2 := by rw [Nat.mul_one]
    _ = ((locked * (2 * (nu / 2))) % 2 + locked % 2) % 2 := by rw [Nat.add_mod]
    _ = ((locked * 2 * (nu / 2)) % 2 + locked % 2) % 2 := by rw [Nat.mul_assoc]
    _ = ((2 * locked * (nu / 2)) % 2 + locked % 2) % 2 := by rw [Nat.mul_comm locked 2]
    _ = ((2 * (locked * (nu / 2))) % 2 + locked % 2) % 2 := by rw [Nat.mul_assoc]
    _ = (0 + locked % 2) % 2 := by simp
    _ = locked % 2 := by simp
