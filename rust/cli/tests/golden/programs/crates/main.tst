// Uses the crate `greet`, named with `--crate greet=greet/lib.tst`.
use greet::hi;

fn main() {
    hi();
    greet::put('\n');
}
