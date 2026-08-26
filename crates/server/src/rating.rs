//! Glicko-2 ratings.
//!
//! Chosen over plain Elo because it models *uncertainty*. A new player's rating
//! converges in a handful of games rather than fifty, which matters enormously
//! when the player base is small at launch and a badly-matched first game is
//! how somebody decides the app is not for them.

use std::f64::consts::PI;

/// Ratings are stored on the familiar 1500-centred scale and converted to
/// Glicko-2's internal one for the maths.
const SCALE: f64 = 173.717_8;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rating {
    /// The number players see.
    pub rating: f64,
    /// How unsure we are, on the same scale. Higher means the rating can move
    /// further after one game.
    pub deviation: f64,
    /// How erratic this player's results are.
    pub volatility: f64,
}

impl Default for Rating {
    fn default() -> Self {
        // 350 is a full provisional deviation: the first few games move the
        // rating a long way, which is the entire point of using Glicko.
        Self {
            rating: 1500.0,
            deviation: 350.0,
            volatility: 0.06,
        }
    }
}

impl Rating {
    /// True while the rating is still a guess. Shown to players with a `?` so
    /// the number does not imply precision it does not have.
    #[must_use]
    pub fn is_provisional(self) -> bool {
        self.deviation > 110.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Win,
    Draw,
    Loss,
}

impl Outcome {
    fn score(self) -> f64 {
        match self {
            Outcome::Win => 1.0,
            Outcome::Draw => 0.5,
            Outcome::Loss => 0.0,
        }
    }

    #[must_use]
    pub fn flip(self) -> Self {
        match self {
            Outcome::Win => Outcome::Loss,
            Outcome::Draw => Outcome::Draw,
            Outcome::Loss => Outcome::Win,
        }
    }
}

/// System constant: how much volatility may change between periods.
///
/// Glickman suggests 0.3-1.2. Lower is more stable; 0.5 is the usual choice for
/// a rating pool that plays frequently.
const TAU: f64 = 0.5;

const CONVERGENCE: f64 = 0.000_001;

/// Updates `player` after games against `opponents`.
///
/// Takes a slice because Glicko-2 is defined over a rating *period* — several
/// games at once — even though we usually call it with one.
#[must_use]
pub fn update(player: Rating, opponents: &[(Rating, Outcome)]) -> Rating {
    if opponents.is_empty() {
        // A player who did not compete only becomes less certain.
        let phi = player.deviation / SCALE;
        let phi_star = (phi * phi + player.volatility * player.volatility).sqrt();
        return Rating {
            deviation: (phi_star * SCALE).min(350.0),
            ..player
        };
    }

    let mu = (player.rating - 1500.0) / SCALE;
    let phi = player.deviation / SCALE;

    let terms: Vec<(f64, f64, f64)> = opponents
        .iter()
        .map(|(opponent, outcome)| {
            let mu_j = (opponent.rating - 1500.0) / SCALE;
            let phi_j = opponent.deviation / SCALE;
            let g = 1.0 / (1.0 + 3.0 * phi_j * phi_j / (PI * PI)).sqrt();
            let e = 1.0 / (1.0 + (-g * (mu - mu_j)).exp());
            (g, e, outcome.score())
        })
        .collect();

    let v_inv: f64 = terms.iter().map(|(g, e, _)| g * g * e * (1.0 - e)).sum();
    let v = 1.0 / v_inv;
    let delta_sum: f64 = terms.iter().map(|(g, e, s)| g * (s - e)).sum();
    let delta = v * delta_sum;

    let sigma = new_volatility(phi, v, delta, player.volatility);

    let phi_star = (phi * phi + sigma * sigma).sqrt();
    let phi_prime = 1.0 / (1.0 / (phi_star * phi_star) + v_inv).sqrt();
    let mu_prime = mu + phi_prime * phi_prime * delta_sum;

    Rating {
        rating: mu_prime * SCALE + 1500.0,
        // Never let certainty exceed what one rating period can justify.
        deviation: (phi_prime * SCALE).clamp(30.0, 350.0),
        volatility: sigma,
    }
}

/// Glickman's illinois-algorithm iteration for the new volatility.
fn new_volatility(phi: f64, v: f64, delta: f64, sigma: f64) -> f64 {
    let a = (sigma * sigma).ln();
    let f = |x: f64| {
        let ex = x.exp();
        let num = ex * (delta * delta - phi * phi - v - ex);
        let den = 2.0 * (phi * phi + v + ex).powi(2);
        num / den - (x - a) / (TAU * TAU)
    };

    let mut big_a = a;
    let mut big_b = if delta * delta > phi * phi + v {
        (delta * delta - phi * phi - v).ln()
    } else {
        let mut k = 1.0;
        while f(a - k * TAU) < 0.0 {
            k += 1.0;
        }
        a - k * TAU
    };

    let mut f_a = f(big_a);
    let mut f_b = f(big_b);

    while (big_b - big_a).abs() > CONVERGENCE {
        let c = big_a + (big_a - big_b) * f_a / (f_b - f_a);
        let f_c = f(c);
        if f_c * f_b <= 0.0 {
            big_a = big_b;
            f_a = f_b;
        } else {
            f_a /= 2.0;
        }
        big_b = c;
        f_b = f_c;
    }

    (big_a / 2.0).exp()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64, tolerance: f64) -> bool {
        (a - b).abs() < tolerance
    }

    /// The worked example from Glickman's own paper, which is the only way to
    /// be sure an implementation of this is right rather than merely plausible.
    #[test]
    fn matches_glickmans_published_example() {
        let player = Rating {
            rating: 1500.0,
            deviation: 200.0,
            volatility: 0.06,
        };
        let opponents = [
            (
                Rating {
                    rating: 1400.0,
                    deviation: 30.0,
                    volatility: 0.06,
                },
                Outcome::Win,
            ),
            (
                Rating {
                    rating: 1550.0,
                    deviation: 100.0,
                    volatility: 0.06,
                },
                Outcome::Loss,
            ),
            (
                Rating {
                    rating: 1700.0,
                    deviation: 300.0,
                    volatility: 0.06,
                },
                Outcome::Loss,
            ),
        ];

        let updated = update(player, &opponents);
        assert!(
            close(updated.rating, 1464.06, 0.05),
            "rating was {}",
            updated.rating
        );
        assert!(
            close(updated.deviation, 151.52, 0.05),
            "deviation was {}",
            updated.deviation
        );
        assert!(
            close(updated.volatility, 0.05999, 0.0001),
            "volatility was {}",
            updated.volatility
        );
    }

    #[test]
    fn beating_a_stronger_player_raises_the_rating() {
        let player = Rating::default();
        let stronger = Rating {
            rating: 1800.0,
            deviation: 50.0,
            volatility: 0.06,
        };
        let after = update(player, &[(stronger, Outcome::Win)]);
        assert!(after.rating > player.rating);
        assert!(
            after.deviation < player.deviation,
            "a played game makes us more certain, not less"
        );
    }

    #[test]
    fn losing_to_a_weaker_player_costs_more_than_losing_to_a_stronger_one() {
        let player = Rating {
            rating: 1600.0,
            deviation: 80.0,
            volatility: 0.06,
        };
        let weak = Rating {
            rating: 1200.0,
            deviation: 80.0,
            volatility: 0.06,
        };
        let strong = Rating {
            rating: 2000.0,
            deviation: 80.0,
            volatility: 0.06,
        };
        let after_weak = update(player, &[(weak, Outcome::Loss)]);
        let after_strong = update(player, &[(strong, Outcome::Loss)]);
        assert!(after_weak.rating < after_strong.rating);
    }

    #[test]
    fn a_provisional_rating_moves_further_than_a_settled_one() {
        // This is the whole reason for using Glicko rather than Elo: a new
        // player should not need fifty games to find their level.
        let opponent = Rating {
            rating: 1500.0,
            deviation: 50.0,
            volatility: 0.06,
        };
        let new_player = Rating::default();
        let settled = Rating {
            rating: 1500.0,
            deviation: 50.0,
            volatility: 0.06,
        };

        let new_after = update(new_player, &[(opponent, Outcome::Win)]);
        let settled_after = update(settled, &[(opponent, Outcome::Win)]);

        assert!(
            new_after.rating - 1500.0 > (settled_after.rating - 1500.0) * 3.0,
            "new {} vs settled {}",
            new_after.rating,
            settled_after.rating
        );
        assert!(new_player.is_provisional());
        assert!(!settled.is_provisional());
    }

    #[test]
    fn not_playing_only_makes_us_less_certain() {
        let player = Rating {
            rating: 1720.0,
            deviation: 60.0,
            volatility: 0.06,
        };
        let after = update(player, &[]);
        assert_eq!(
            after.rating, player.rating,
            "an unplayed game is not a result"
        );
        assert!(after.deviation > player.deviation);
        assert!(after.deviation <= 350.0, "uncertainty is capped");
    }

    #[test]
    fn a_draw_between_equals_barely_moves_anything() {
        let a = Rating {
            rating: 1500.0,
            deviation: 60.0,
            volatility: 0.06,
        };
        let after = update(a, &[(a, Outcome::Draw)]);
        assert!(close(after.rating, 1500.0, 1.0), "was {}", after.rating);
    }

    #[test]
    fn deviation_never_leaves_its_bounds() {
        let mut player = Rating::default();
        let opponent = Rating {
            rating: 1500.0,
            deviation: 40.0,
            volatility: 0.06,
        };
        for _ in 0..500 {
            player = update(player, &[(opponent, Outcome::Draw)]);
            assert!(
                (30.0..=350.0).contains(&player.deviation),
                "deviation escaped: {}",
                player.deviation
            );
        }
    }

    #[test]
    fn outcomes_flip_symmetrically() {
        assert_eq!(Outcome::Win.flip(), Outcome::Loss);
        assert_eq!(Outcome::Draw.flip(), Outcome::Draw);
        assert_eq!(Outcome::Loss.flip(), Outcome::Win);
    }
}

/// Which rating pool a time control belongs to.
///
/// Rating by exact time control ("5+0" separately from "5+3") looks tempting
/// and is a trap: it shatters a player's games across a dozen pools, so every
/// one of them stays provisional forever and none of the numbers mean anything.
/// Four buckets, chosen on estimated game length rather than the base time, so
/// that a heavily-incremented short game lands with the slower games it
/// actually resembles.
#[must_use]
pub fn speed(time_control: &str) -> &'static str {
    let Some((initial_ms, increment_ms)) = crate::game::room::parse_time_control(time_control)
    else {
        return "blitz";
    };
    // The conventional estimate: base plus the increment over a 40-move game.
    let estimate_s = (initial_ms + 40 * increment_ms) / 1000;
    match estimate_s {
        0..=179 => "bullet",
        180..=479 => "blitz",
        480..=1499 => "rapid",
        _ => "classical",
    }
}

#[cfg(test)]
mod speed_tests {
    use super::speed;

    #[test]
    fn buckets_by_estimated_length_not_base_time() {
        assert_eq!(speed("1+0"), "bullet");
        assert_eq!(speed("3+0"), "blitz");
        assert_eq!(speed("5+0"), "blitz");
        assert_eq!(speed("10+0"), "rapid");
        assert_eq!(speed("30+0"), "classical");
        // 2+10 is nominally a two-minute game and plays like a ten-minute one.
        assert_eq!(speed("2+10"), "rapid");
    }

    #[test]
    fn related_controls_share_a_pool() {
        // The whole point: these must not be separate ratings.
        assert_eq!(speed("5+0"), speed("5+3"));
        assert_eq!(speed("3+0"), speed("3+2"));
    }

    #[test]
    fn nonsense_falls_back_rather_than_panicking() {
        assert_eq!(speed("not a time control"), "blitz");
        assert_eq!(speed(""), "blitz");
    }
}
