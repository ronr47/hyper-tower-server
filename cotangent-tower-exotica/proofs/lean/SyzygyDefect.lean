-- Machine-checked characteristic-2 parity fragment for SyzygyDefect (T-02)
namespace SyzygyDefect

def f2_add (a b : Bool) : Bool := xor a b

def f2_mul (a b : Bool) : Bool := a && b

theorem f2_add_self_zero (a : Bool) : f2_add a a = false := by
  cases a <;> rfl

theorem f2_mul_comm (a b : Bool) : f2_mul a b = f2_mul b a := by
  cases a <;> cases b <;> rfl

theorem char2_syzygy_witness :
    let w_trunc : Bool := false
    let syz_01 : Bool := true
    let defect : Bool := f2_add w_trunc syz_01
    defect = true := by
  rfl

end SyzygyDefect
