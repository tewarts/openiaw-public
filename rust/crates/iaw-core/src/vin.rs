//! VIN decoding: what a 17-character vehicle identification number says about the car, from published rules only.
//!
//! None of the early IAW ECUs sends a VIN (the ID frame names the ECU, not the car), so the VIN is the one the user
//! types in the car profile, or one found in a KWP2000 ECU's identification text. Nothing is sent to ask for it.
//!
//! Sources:
//! - Layout (ISO 3779): positions 1-3 the maker (WMI), 4-9 the vehicle (VDS), 10-17 the vehicle's own (VIS); the
//!   letters I, O and Q are never used.
//! - Check digit and model year: 49 CFR 565.15 (Tables III-V: values, weights, remainder 10 written X) and the year
//!   codes (1980 = A, skipping I, O, Q, U, Z and 0, so 1980-2000 = A-Y and 2001-2009 = 1-9; with position 7 a letter
//!   the same codes mean 2010-2039). These are rules for cars sold in North America: a European VIN often has 0 in
//!   positions 9 and 10 (Wikibooks, Ferrari VIN codes: "Europe: 0").
//! - Makers: Wikibooks, World Manufacturer Identifier list (ZLA Lancia, ZFA Fiat, ZFF Ferrari, ...).
//! - Ferrari (1980 layout): Wikibooks, Ferrari VIN codes: position 4 the engine (G: F40, F120 A, Europe;
//!   M: F40, F120 D, USA 1990-1992), positions 6-7 the model (34: F40), position 8 the market.
//! - Lancia Delta: type 831 is the first Delta (every published Delta VIN starts ZLA831); the Integrale VINs
//!   published by classic-car listings all start ZLA831AB, but what the letters AB stand for is not sourced.

/// One line of the decode: what it is, what it says, and whether it is a warning.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub label: String,
    pub value: String,
    pub warn: bool,
}

fn line(label: &str, value: impl Into<String>, warn: bool) -> Line {
    Line { label: label.into(), value: value.into(), warn }
}

/// The VIN as typed, in capitals, without spaces, dashes or dots.
pub fn normalise(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace() && !matches!(c, '-' | '.' | '/')).collect::<String>().to_uppercase()
}

/// The 49 CFR 565.15 Table III value of a character, or None for one a VIN never uses.
fn value(c: char) -> Option<u32> {
    match c {
        '0'..='9' => c.to_digit(10),
        'A' | 'J' => Some(1),
        'B' | 'K' | 'S' => Some(2),
        'C' | 'L' | 'T' => Some(3),
        'D' | 'M' | 'U' => Some(4),
        'E' | 'N' | 'V' => Some(5),
        'F' | 'W' => Some(6),
        'G' | 'P' | 'X' => Some(7),
        'H' | 'Y' => Some(8),
        'R' | 'Z' => Some(9),
        _ => None,
    }
}

const WEIGHTS: [u32; 17] = [8, 7, 6, 5, 4, 3, 2, 10, 0, 9, 8, 7, 6, 5, 4, 3, 2];

/// The check digit position 9 should hold, or None when a character is not a VIN character.
pub fn check_digit(vin: &str) -> Option<char> {
    let chars: Vec<char> = vin.chars().collect();
    if chars.len() != 17 {
        return None;
    }
    let mut sum = 0;
    for (c, w) in chars.iter().zip(WEIGHTS) {
        sum += value(*c)? * w;
    }
    Some(match sum % 11 {
        10 => 'X',
        r => char::from_digit(r, 10).unwrap_or('?'),
    })
}

/// The year codes in order from 1980 (and again from 2010).
const YEAR_CODES: &str = "ABCDEFGHJKLMNPRSTVWXY123456789";

/// The model year position 10 gives under the North American rule; position 7 a digit means 1980-2009.
pub fn model_year(vin: &str) -> Option<u32> {
    let chars: Vec<char> = vin.chars().collect();
    if chars.len() != 17 {
        return None;
    }
    let i = YEAR_CODES.find(chars[9])? as u32;
    Some(if chars[6].is_ascii_digit() { 1980 + i } else { 2010 + i })
}

const MAKERS: [(&str, &str); 14] = [
    ("ZLA", "Lancia"),
    ("ZFA", "Fiat"),
    ("ZFF", "Ferrari"),
    ("ZDF", "Ferrari (Dino)"),
    ("ZAR", "Alfa Romeo"),
    ("ZAM", "Maserati"),
    ("ZHW", "Lamborghini"),
    ("ZDM", "Ducati"),
    ("ZD4", "Aprilia"),
    ("ZGU", "Moto Guzzi"),
    ("ZCG", "Cagiva / MV Agusta"),
    ("ZAP", "Piaggio, Vespa, Gilera"),
    ("ZBN", "Benelli"),
    ("ZFC", "Fiat (trucks)"),
];

/// Where a maker is, from the first character (ISO 3779 regions; ZA-ZU is Italy).
fn region(vin: &str) -> &'static str {
    let mut c = vin.chars();
    let (a, b) = (c.next().unwrap_or(' '), c.next().unwrap_or(' '));
    match a {
        'Z' if ('A'..='U').contains(&b) => "Italy",
        'W' => "Germany",
        'S'..='Z' => "Europe",
        '1'..='5' => "North America",
        '6' | '7' => "Oceania",
        '8' | '9' => "South America",
        'A'..='C' => "Africa",
        'E' | 'H'..='R' => "Asia",
        _ => "not a known region",
    }
}

/// A 17-character VIN-shaped word in `text` (a KWP2000 ECU's identification), with a maker this program knows.
pub fn find_in(text: &str) -> Option<String> {
    text.split(|c: char| !c.is_ascii_alphanumeric())
        .map(str::to_uppercase)
        .find(|w| w.len() == 17 && w.chars().all(|c| value(c).is_some()) && MAKERS.iter().any(|(k, _)| w.starts_with(k)))
}

/// Everything the VIN says, line by line. Empty text gives no lines.
pub fn decode(text: &str) -> Vec<Line> {
    let vin = normalise(text);
    let mut out = Vec::new();
    if vin.is_empty() {
        return out;
    }
    let bad: Vec<char> = vin.chars().filter(|c| value(*c).is_none()).collect();
    if !bad.is_empty() {
        let mut why = format!("{} never appear in a VIN", bad.iter().map(|c| c.to_string()).collect::<Vec<_>>().join(", "));
        if bad.iter().any(|c| matches!(c, 'O' | 'Q')) {
            why.push_str(" (O and Q are usually a 0 misread)");
        }
        if bad.contains(&'I') {
            why.push_str(" (I is usually a 1 misread)");
        }
        out.push(line("Characters", why, true));
    }
    // a character outside ASCII is never in a VIN (said above); counting bytes or slicing by them would go wrong
    if !vin.is_ascii() {
        return out;
    }
    if vin.len() != 17 {
        out.push(line(
            "Length",
            format!("{} characters, not 17: a chassis number from before 1981 has its own form and is not decoded here", vin.len()),
            true,
        ));
        return out;
    }
    let wmi = &vin[..3];
    let maker = MAKERS.iter().find(|(k, _)| *k == wmi).map(|(_, m)| *m);
    out.push(line("Maker", format!("{} ({wmi}, {})", maker.unwrap_or("not in this program's list"), region(&vin)), false));

    let c: Vec<char> = vin.chars().collect();
    match wmi {
        "ZLA" if &vin[3..6] == "831" => {
            out.push(line("Model", format!("Delta, first series (type 831{}{})", c[6], c[7]), false));
        }
        "ZFF" if c[6].is_ascii_digit() => {
            let model = match &vin[5..7] {
                "34" => Some("F40"),
                _ => None,
            };
            if let Some(m) = model {
                out.push(line("Model", m, false));
            }
            let engine = match c[3] {
                'G' => Some("F120 A, 2936 cc twin-turbo V8 (Europe)"),
                'M' => Some("F120 D, 2936 cc twin-turbo V8 (USA, 1990-1992)"),
                _ => None,
            };
            if let (Some("F40"), Some(e)) = (model, engine) {
                out.push(line("Engine", e, false));
            }
            let market = match c[7] {
                'A' => Some("North America, left-hand drive"),
                'B' => Some("Europe, left-hand drive"),
                'C' => Some("UK and other right-hand drive markets"),
                'S' => Some("Switzerland or Sweden, left-hand drive"),
                _ => None,
            };
            if let Some(m) = market {
                out.push(line("Market", m, false));
            }
        }
        _ => {}
    }

    let european_zeros = c[8] == '0' && c[9] == '0';
    match check_digit(&vin) {
        Some(d) if d == c[8] => out.push(line("Check digit", format!("{d}: correct"), false)),
        Some(_) if european_zeros => {
            out.push(line("Check digit", "none (0): usual for a car built for Europe, so a typing mistake cannot be caught", false))
        }
        Some(d) => out.push(line(
            "Check digit",
            format!("{} given, {d} expected. On a car built for North America this means a character is wrong; many European VINs carry no check digit", c[8]),
            true,
        )),
        None => {}
    }
    match model_year(&vin) {
        _ if european_zeros || c[9] == '0' => out.push(line("Model year", "not coded (0, as on European cars)", false)),
        Some(y) => out.push(line("Model year", format!("{y}, if the car was built for North America (position 10 is not a year on every European VIN)"), false)),
        None => out.push(line("Model year", format!("'{}' is not a year code", c[9]), false)),
    }
    out.push(line("Serial", vin[11..].to_string(), false));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_letter_outside_ascii_is_refused_not_a_crash() {
        // 15 characters and an e-acute are 17 bytes: this used to slice inside the e-acute and crash
        let got = decode("ZLA831AB00000é1");
        assert!(got.iter().any(|l| l.label == "Characters" && l.warn));
        assert!(!got.iter().any(|l| l.label == "Maker"));
    }

    fn get<'a>(lines: &'a [Line], label: &str) -> &'a Line {
        lines.iter().find(|l| l.label == label).unwrap_or_else(|| panic!("no {label} in {lines:?}"))
    }

    #[test]
    fn check_digit_matches_the_cfr_rule() {
        // the worked example used across VIN references (a 49 CFR 565 check digit of X)
        assert_eq!(check_digit("1M8GDM9AXKP042788"), Some('X'));
        assert_eq!(check_digit("11111111111111111"), Some('1'));
        assert_eq!(check_digit("1M8GDM9AXKP04278"), None);
        assert_eq!(check_digit("1M8GDM9AXKP04278O"), None);
    }

    #[test]
    fn year_codes() {
        assert_eq!(model_year("1M8GDM9AXKP042788"), Some(1989)); // K, position 7 a digit
        assert_eq!(model_year("ZFFMN34A0L0086000"), Some(1990));
        assert_eq!(model_year("ZFFMN34A0Y0086000"), Some(2000));
        assert_eq!(model_year("ZFFMN34A010086000"), Some(2001));
        assert_eq!(model_year("ZFF79ALA0K0086000"), Some(2019)); // position 7 a letter: 2010-2039
    }

    #[test]
    fn a_european_delta_integrale() {
        let d = decode("zla 831ab0 00526809");
        assert_eq!(get(&d, "Maker").value, "Lancia (ZLA, Italy)");
        assert!(get(&d, "Model").value.starts_with("Delta, first series (type 831AB)"));
        assert!(!get(&d, "Check digit").warn);
        assert!(get(&d, "Model year").value.starts_with("not coded"));
        assert_eq!(get(&d, "Serial").value, "526809");
    }

    #[test]
    fn a_us_f40() {
        let mut vin: Vec<char> = "ZFFMN34A0L0086000".chars().collect();
        vin[8] = check_digit(&vin.iter().collect::<String>()).unwrap();
        let vin: String = vin.into_iter().collect();
        let d = decode(&vin);
        assert_eq!(get(&d, "Model").value, "F40");
        assert!(get(&d, "Engine").value.contains("USA"));
        assert!(get(&d, "Market").value.starts_with("North America"));
        assert!(get(&d, "Check digit").value.ends_with("correct"));
        assert!(get(&d, "Model year").value.starts_with("1990"));
    }

    #[test]
    fn a_wrong_check_digit_and_bad_characters_are_flagged() {
        let d = decode("ZFFMN34A5L0086000");
        assert!(get(&d, "Check digit").warn);
        let d = decode("ZLA831AB0OO526809");
        assert!(get(&d, "Characters").warn);
        assert!(get(&d, "Characters").value.contains("0 misread"));
        assert!(decode("").is_empty());
        assert!(get(&decode("831AB 123456"), "Length").warn);
    }

    #[test]
    fn found_in_an_identification_text() {
        assert_eq!(find_in("1037 · ZDM1BB4V24B012345 · 5AM"), Some("ZDM1BB4V24B012345".into()));
        assert_eq!(find_in("ABCDEFGHJKLMNPRST"), None); // VIN-shaped, but no maker known here
        assert_eq!(find_in("no vin"), None);
    }
}
