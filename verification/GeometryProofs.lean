import FcsRawGeometry

open Aeneas Aeneas.Std Result
open fcs_raw_geometry

set_option maxHeartbeats 1000000

/-- An active area is taken exactly when it is non-empty and inside the image, and then it is
    that rectangle: what the decoder reads lies inside the stored samples. -/
theorem active_area_spec (width height top left bottom right : U32) :
    geometry.active_area width height top left bottom right ⦃ result =>
      match result with
      | none => ¬(top.val < bottom.val ∧ bottom.val ≤ height.val ∧
          left.val < right.val ∧ right.val ≤ width.val)
      | some (x, y, w, h) =>
        x.val = left.val ∧ y.val = top.val ∧ 0 < w.val ∧ 0 < h.val ∧
        x.val + w.val = right.val ∧ y.val + h.val = bottom.val ∧
        x.val + w.val ≤ width.val ∧ y.val + h.val ≤ height.val ⦄ := by
  unfold geometry.active_area
  step*
  scalar_tac

#print axioms active_area_spec

/-- A default crop is taken exactly when it is non-empty and inside its area, and then it is
    the crop as given. -/
theorem default_crop_spec (width height x y w h : U32) :
    geometry.default_crop width height x y w h ⦃ result =>
      match result with
      | none => ¬(0 < w.val ∧ 0 < h.val ∧ x.val + w.val ≤ width.val ∧ y.val + h.val ≤ height.val)
      | some (cx, cy, cw, ch) =>
        cx = x ∧ cy = y ∧ cw = w ∧ ch = h ∧ 0 < w.val ∧ 0 < h.val ∧
        x.val + w.val ≤ width.val ∧ y.val + h.val ≤ height.val ⦄ := by
  unfold geometry.default_crop
  step*
  scalar_tac

#print axioms default_crop_spec

@[step]
theorem larger_spec (a b : U32) :
    geometry.larger a b ⦃ m =>
      a.val ≤ m.val ∧ b.val ≤ m.val ∧ (m.val = a.val ∨ m.val = b.val) ⦄ := by
  unfold geometry.larger
  step*

@[step]
theorem smaller_spec (a b : U32) :
    geometry.smaller a b ⦃ m =>
      m.val ≤ a.val ∧ m.val ≤ b.val ∧ (m.val = a.val ∨ m.val = b.val) ⦄ := by
  unfold geometry.smaller
  step*

/-- A crop held to a TrimBounds' rectangle is not empty and lies inside that rectangle; and inside
    the crop too, where the two share anything. -/
theorem trimmed_crop_spec (x y w h top left bottom right : U32)
    (hx : x.val + w.val ≤ U32.max) (hy : y.val + h.val ≤ U32.max)
    (hrows : top.val < bottom.val) (hcols : left.val < right.val) :
    geometry.trimmed_crop (x, y, w, h) top left bottom right ⦃ result =>
      match result with
      | (cx, cy, cw, ch) =>
        0 < cw.val ∧ 0 < ch.val ∧
        left.val ≤ cx.val ∧ cx.val + cw.val ≤ right.val ∧
        top.val ≤ cy.val ∧ cy.val + ch.val ≤ bottom.val ∧
        (x.val < right.val ∧ left.val < x.val + w.val ∧
          y.val < bottom.val ∧ top.val < y.val + h.val ∧ 0 < w.val ∧ 0 < h.val →
          x.val ≤ cx.val ∧ cx.val + cw.val ≤ x.val + w.val ∧
          y.val ≤ cy.val ∧ cy.val + ch.val ≤ y.val + h.val) ⦄ := by
  unfold geometry.trimmed_crop
  step*
  all_goals scalar_tac

#print axioms trimmed_crop_spec

/-- A row of `cols` samples of `bits` bits takes the bits rounded up to whole bytes, and is
    refused only when the bit count overflows. -/
theorem row_bytes_spec (cols bits : Usize) :
    geometry.row_bytes cols bits ⦃ result =>
      match result with
      | some n => n.val = (cols.val * bits.val + 7) / 8
      | none => Usize.max < cols.val * bits.val ⦄ := by
  unfold geometry.row_bytes
  have hm := Usize.checked_mul_bv_spec cols bits
  simp only [lift, bind_ok]
  cases hmul : Usize.checked_mul cols bits with
  | none =>
    simp only [hmul] at hm ⊢
    simp only [WP.spec_ok]
    exact hm
  | some total =>
    simp only [hmul] at hm ⊢
    step*

#print axioms row_bytes_spec

/-- The orientation that undoes `o`: turning left undoes turning right, and all others undo
    themselves. The numbers are written as Aeneas writes those of a match. -/
def undoes (o back : U16) : Prop :=
  (o = ⟨6#16⟩ ∧ back = ⟨8#16⟩) ∨ (o = ⟨8#16⟩ ∧ back = ⟨6#16⟩) ∨
  (o ≠ ⟨6#16⟩ ∧ o ≠ ⟨8#16⟩ ∧ back = o)

/-- Every pixel of the upright picture comes from one inside the stored picture, whose own place
    in the upright one is that pixel's: so each stored pixel is used, and once. The sizes are
    those of a picture in memory. -/
theorem upright_source_spec (width height x y : Usize) (o back : U16) (w h : Usize)
    (hback : undoes o back)
    (hsize : geometry.upright_size width height o = ok (w, h))
    (hx : x.val < w.val) (hy : y.val < h.val) :
    geometry.upright_source width height o x y ⦃ result =>
      match result with
      | (sx, sy) =>
        sx.val < width.val ∧ sy.val < height.val ∧
        geometry.upright_size w h back = ok (width, height) ∧
        geometry.upright_source w h back sx sy ⦃ r => r = (x, y) ⦄ ⦄ := by
  unfold geometry.upright_size at hsize
  conv => arg 1; unfold geometry.upright_source
  rcases hback with ⟨rfl, rfl⟩ | ⟨rfl, rfl⟩ | ⟨h6, h8, rfl⟩
  all_goals split at hsize
  all_goals try contradiction
  all_goals simp only [ok.injEq, Prod.mk.injEq] at hsize
  all_goals obtain ⟨rfl, rfl⟩ := hsize
  all_goals split
  all_goals try contradiction
  all_goals step*
  all_goals refine ⟨by scalar_tac, by scalar_tac, ?_, ?_⟩
  all_goals first | unfold geometry.upright_size | unfold geometry.upright_source
  all_goals split
  all_goals try first | contradiction | rfl
  all_goals step*
  all_goals exact ⟨by scalar_tac, by scalar_tac⟩

#print axioms upright_source_spec
