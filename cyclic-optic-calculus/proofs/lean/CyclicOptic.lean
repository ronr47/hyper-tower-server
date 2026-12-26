-- Machine-checked fragment for cycle-bounded absorption and horizon truncation (T-01 / L-01)

inductive ResId where
  | bot
  | e
  | a
  | b
  deriving DecidableEq, Repr

inductive ResTerm where
  | atom : ResId -> ResTerm
  | seq  : ResTerm -> ResTerm -> ResTerm
  | loop : Nat -> ResTerm -> ResTerm
  deriving DecidableEq, Repr

def stepR1R2 (horizon : Nat) : ResTerm -> ResTerm
  | ResTerm.loop k _ =>
      if k > horizon then ResTerm.atom ResId.bot else ResTerm.loop k (ResTerm.atom ResId.bot)
  | ResTerm.seq (ResTerm.atom ResId.bot) _ => ResTerm.atom ResId.bot
  | ResTerm.seq _ (ResTerm.atom ResId.bot) => ResTerm.atom ResId.bot
  | t => t

theorem loop_past_horizon_to_bot (horizon k : Nat) (inner : ResTerm) (h : k > horizon) :
    stepR1R2 horizon (ResTerm.loop k inner) = ResTerm.atom ResId.bot := by
  simp [stepR1R2, h]

theorem bot_left_absorbs (horizon : Nat) (rhs : ResTerm) :
    stepR1R2 horizon (ResTerm.seq (ResTerm.atom ResId.bot) rhs) = ResTerm.atom ResId.bot := by
  simp [stepR1R2]
