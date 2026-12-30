//! Levenberg-Marquardt damped least-squares solver.
//!
//! Failed attempts are isolated in the parameter store and reverted before
//! returning so callers never receive a partial solution.

use crate::solvers::SolveStatus;
use crate::subsystem::SubSystem;
use crate::util::ParamStore;

const EPS: f64 = 1e-10;
const EPS1: f64 = 1e-80;
const TAU: f64 = 1e-3;
const MAX_ITER: usize = 100;
/// Up to this many free parameters the full [`MAX_ITER`] iterations are
/// allowed; above it the budget shrinks in proportion, because every
/// iteration factors a dense `xsize x xsize` matrix.
const BUDGET_SIZE: usize = 100;
const MIN_ITER: usize = 10;

/// Outer iterations allowed for a subsystem with `xsize` free parameters. It
/// depends only on the size, not the clock, so a run is the same on every
/// machine (K5-013).
pub(crate) fn iteration_budget(xsize: usize) -> usize {
    (MAX_ITER * BUDGET_SIZE / xsize.max(BUDGET_SIZE)).max(MIN_ITER)
}

pub fn solve_lm(sub: &SubSystem, store: &mut ParamStore) -> SolveStatus {
    let xsize = sub.p_size();
    if xsize == 0 {
        return SolveStatus::Success;
    }
    let max_iter = iteration_budget(xsize);

    let snapshot = store.redirect();

    let mut x = sub.get_params(store);
    // Relative to the coordinate magnitude, as in dogleg (K5-011).
    let eps = EPS.max(x.amax() * super::dogleg::RELATIVE_TOL);
    let mut e = -sub.calc_residual(store);

    let diverging_lim = 1e6 * e.norm_squared() + 1e12;
    let mut nu = 2.0_f64;
    let mut mu = 0.0_f64;
    let mut stop = 0u8;

    'outer: for iter in 0..max_iter {
        let err = e.norm_squared();
        if err <= eps * eps {
            stop = 1;
            break;
        } else if err > diverging_lim || err.is_nan() {
            stop = 6;
            break;
        }

        let j = sub.calc_jacobi(store);
        let mut a = j.transpose() * &j;
        let g = j.transpose() * &e;

        let g_inf = g.amax();
        let diag_a = a.diagonal().clone_owned();

        if g_inf <= EPS1 {
            stop = 2;
            break;
        }

        if iter == 0 {
            mu = TAU * diag_a.amax();
        }

        let mut k = 0u32;
        loop {
            if k >= 50 {
                break;
            }

            for i in 0..xsize {
                a[(i, i)] += mu;
            }

            let h = a
                .clone()
                .lu()
                .solve(&g)
                .unwrap_or_else(|| nalgebra::DVector::zeros(xsize));
            let rel_error = (&a * &h - &g).norm() / g.norm();

            if rel_error < 1e-5 {
                let scale = sub.max_step(store, h.as_slice(), 1e10);
                let h = if scale < 1.0 { &h * scale } else { h };

                let x_new = &x + &h;
                let h_norm = h.norm_squared();

                if h_norm <= EPS1 * EPS1 * x.norm() {
                    stop = 3;
                    break;
                } else if h_norm >= (x.norm() + EPS1) / (f64::EPSILON * f64::EPSILON) {
                    stop = 4;
                    break;
                }

                sub.set_params(store, &x_new);
                let e_new = -sub.calc_residual(store);

                let df = e.norm_squared() - e_new.norm_squared();
                let dl = h.dot(&(&h * mu + &g));

                if df > 0.0 && dl > 0.0 {
                    let tmp = 2.0 * df / dl - 1.0;
                    mu *= (1.0 / 3.0_f64).max(1.0 - tmp * tmp * tmp);
                    nu = 2.0;
                    x = x_new;
                    e = e_new;
                    break;
                }
                // Rejected: undo the trial write into the store (no
                // separate scratch copy here to have kept it out of in the
                // first place -- see the module doc).
                sub.set_params(store, &x);
            }

            // Rejected (or the linear solve was unreliable): back off and
            // retry with a fresh damping factor.
            mu *= nu;
            nu *= 2.0;
            for i in 0..xsize {
                a[(i, i)] = diag_a[i];
            }
            k += 1;
        }

        if stop != 0 {
            break 'outer;
        }
        if k > 50 {
            // Dead code upstream (see module doc) -- kept for fidelity.
            stop = 7;
            break 'outer;
        }
    }

    if stop != 1 {
        store.revert(&snapshot);
        return SolveStatus::Failed;
    }
    SolveStatus::Success
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::constraints::point_line::P2PDistance;
    use crate::geo::Point;
    use std::rc::Rc;

    #[test]
    fn solves_a_single_p2p_distance_by_moving_the_free_point() {
        let mut store = ParamStore::new();
        let p1 = Point::new(store.add(0.0, true), store.add(0.0, true));
        let p2 = Point::new(store.add(1.0, false), store.add(0.0, false));
        let distance = store.add(5.0, true);

        let constr: Rc<dyn crate::constraints::Constraint> =
            Rc::new(P2PDistance::new(p1, p2, distance));
        let sub = SubSystem::new(vec![constr], &[p2.x, p2.y]);

        let status = solve_lm(&sub, &mut store);
        assert_eq!(status, SolveStatus::Success);
        assert!(sub.error(&store).abs() < 1e-9);

        let dx = store.get(p1.x) - store.get(p2.x);
        let dy = store.get(p1.y) - store.get(p2.y);
        assert!(((dx * dx + dy * dy).sqrt() - 5.0).abs() < 1e-6);
    }

    #[test]
    fn a_zero_parameter_subsystem_trivially_succeeds() {
        let mut store = ParamStore::new();
        let sub = SubSystem::new(vec![], &[]);
        assert_eq!(solve_lm(&sub, &mut store), SolveStatus::Success);
    }

    #[test]
    fn the_iteration_budget_is_full_for_small_systems_and_shrinks_for_large_ones() {
        assert_eq!(iteration_budget(2), MAX_ITER);
        assert_eq!(iteration_budget(BUDGET_SIZE), MAX_ITER);
        assert_eq!(iteration_budget(400), 25);
        assert_eq!(iteration_budget(100_000), MIN_ITER);
    }

    #[test]
    fn an_infeasible_subsystem_fails_and_restores_its_parameters() {
        // One free point must be 5 from the origin and 1 from it at once.
        let mut store = ParamStore::new();
        let origin = Point::new(store.add(0.0, true), store.add(0.0, true));
        let point = Point::new(store.add(3.0, false), store.add(0.0, false));
        let far = store.add(5.0, true);
        let near = store.add(1.0, true);
        let constraints: Vec<Rc<dyn crate::constraints::Constraint>> = vec![
            Rc::new(P2PDistance::new(point, origin, far)),
            Rc::new(P2PDistance::new(point, origin, near)),
        ];
        let sub = SubSystem::new(constraints, &[point.x, point.y]);
        let before = (store.get(point.x), store.get(point.y));

        assert_eq!(solve_lm(&sub, &mut store), SolveStatus::Failed);
        assert_eq!(store.get(point.x).to_bits(), before.0.to_bits());
        assert_eq!(store.get(point.y).to_bits(), before.1.to_bits());
    }
}
