import Mathlib.Basic.Real.Basic
import Mathlib.Tactic

/-! The straightening of `src/edit/frame.rs` and the way back, which healing finds a spot by. Written
here by hand over the real numbers, as Aeneas has no floats: this proves the formulas, and the tests
that the code has them. -/

namespace FcsRaw

/-- What `Frame` holds of the frame: half its diagonal, its middle, the turn and the lean. -/
structure Frame where
  (half midX midY sin cos leanX leanY : ℝ)
  (cropX cropY cropW cropH sizeW sizeH : ℝ)

namespace Frame

noncomputable def back (f : Frame) (x y : ℝ) : ℝ × ℝ :=
  let dx := x - f.midX
  let dy := y - f.midY
  (dx * f.cos + dy * f.sin, dy * f.cos - dx * f.sin)

noncomputable def depth (f : Frame) (x y : ℝ) : ℝ :=
  let d := f.back x y
  1 + (f.leanX * d.1 + f.leanY * d.2) / f.half

/-- `Frame::straightened`, before its horizon. -/
noncomputable def straightened (f : Frame) (x y : ℝ) : ℝ × ℝ :=
  let d := f.back x y
  (d.1 / f.depth x y + f.midX, d.2 / f.depth x y + f.midY)

/-- `Frame::upright`, in pixels of the upright frame. -/
noncomputable def upright (f : Frame) (x y : ℝ) : ℝ × ℝ :=
  f.straightened (f.cropX + x * (f.cropW / f.sizeW)) (f.cropY + y * (f.cropH / f.sizeH))

noncomputable def near (f : Frame) (x y : ℝ) : ℝ :=
  1 - (f.leanX * (x - f.midX) + f.leanY * (y - f.midY)) / f.half

/-- `Frame::rendered` up to its crop. -/
noncomputable def undone (f : Frame) (x y : ℝ) : ℝ × ℝ :=
  let dx := (x - f.midX) / f.near x y
  let dy := (y - f.midY) / f.near x y
  (dx * f.cos - dy * f.sin + f.midX, dy * f.cos + dx * f.sin + f.midY)

/-- `Frame::rendered`. -/
noncomputable def rendered (f : Frame) (x y : ℝ) : ℝ × ℝ :=
  let place := f.undone x y
  ((place.1 - f.cropX) * f.sizeW / f.cropW, (place.2 - f.cropY) * f.sizeH / f.cropH)

/-- What is before the horizon on the way there is on the way back. -/
theorem near_straightened (f : Frame) (x y : ℝ) (deep : 0 < f.depth x y) :
    f.near (f.straightened x y).1 (f.straightened x y).2 = (f.depth x y)⁻¹ := by
  have whole : (f.leanX * (f.back x y).1 + f.leanY * (f.back x y).2) / f.half =
      f.depth x y - 1 := by
    simp only [depth]; ring
  have parts : f.near (f.straightened x y).1 (f.straightened x y).2 =
      1 - (f.leanX * (f.back x y).1 + f.leanY * (f.back x y).2) / f.half / f.depth x y := by
    simp only [near, straightened]; ring
  rw [parts, whole]
  field_simp
  ring

theorem undone_straightened (f : Frame) (x y : ℝ) (turn : f.sin ^ 2 + f.cos ^ 2 = 1)
    (deep : 0 < f.depth x y) :
    f.undone (f.straightened x y).1 (f.straightened x y).2 = (x, y) := by
  have cancel (v m : ℝ) : (v / f.depth x y + m - m) / (f.depth x y)⁻¹ = v := by
    rw [add_sub_cancel_right, div_inv_eq_mul, div_mul_cancel₀ _ deep.ne']
  simp only [undone, f.near_straightened x y deep]
  simp only [straightened, cancel, back]
  ext
  · linear_combination (x - f.midX) * turn
  · linear_combination (y - f.midY) * turn

/-- The way back from the upright frame ends where the way there began. -/
theorem rendered_upright (f : Frame) (x y : ℝ) (turn : f.sin ^ 2 + f.cos ^ 2 = 1)
    (crop : 0 < f.cropW ∧ 0 < f.cropH) (size : 0 < f.sizeW ∧ 0 < f.sizeH)
    (deep : 0 < f.depth (f.cropX + x * (f.cropW / f.sizeW)) (f.cropY + y * (f.cropH / f.sizeH))) :
    f.rendered (f.upright x y).1 (f.upright x y).2 = (x, y) := by
  have scaled (c v n s : ℝ) (hn : n ≠ 0) (hs : s ≠ 0) : (c + v * (n / s) - c) * s / n = v := by
    field_simp
    ring
  simp only [rendered, upright, f.undone_straightened _ _ turn deep]
  exact Prod.ext (scaled _ _ _ _ crop.1.ne' size.1.ne') (scaled _ _ _ _ crop.2.ne' size.2.ne')

end Frame

end FcsRaw

#print axioms FcsRaw.Frame.rendered_upright
