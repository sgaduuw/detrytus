// trynum's tests/floats.rs operators_compare_as_ieee: the comparisons
// through Tryst's operators, which floats.txt's cases reach through
// trynum's partial_cmp: lt and le and their mirrors, a NaN unordered.

mod floats;

use floats::float;

// isa.md 7.11's encodings, as trynum names them: E = +364 with M = 0 is
// the default NaN, with M = +3^20 or -3^20 an infinity.
const NAN: Word = 3807568565892;
const INFINITY: Word = 3807568565892 + 3486784401;
const NEG_INFINITY: Word = 3807568565892 - 3486784401;

#[test]
fn operators_compare_as_ieee() {
    let one = 1 as Float;
    let two = one + one;
    assert(one < two && one <= two && two > one && two >= one && one <= one);
    assert(one == one && one != two);
    let nan = float(NAN);
    assert(!(nan < one) && !(nan <= one) && !(nan > one) && !(nan >= one));
    // nan.partial_cmp(&nan).is_none(): neither less, greater nor equal.
    assert(nan != nan && !(nan < nan) && !(nan > nan) && !(nan == nan));
    assert(float(NEG_INFINITY) < -two && float(INFINITY) > two);
}
