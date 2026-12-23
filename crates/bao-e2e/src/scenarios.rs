/// What must happen once the keys are typed.
pub enum Then {
    Nothing,
    /// A hint appears while the text is still `unchanged`, and the hotkey applies it.
    AcceptHint {
        unchanged: &'static str,
    },
    /// A hint appears, and typing this character takes it away.
    TypeOn(char),
    /// No hint appears.
    NoHint,
}

pub struct Scenario {
    pub name: &'static str,
    /// Typed one key at a time. `\u{8}` is Backspace.
    pub keys: &'static str,
    pub expected: &'static str,
    /// Types `keys` this many times over and expects `expected` as often.
    pub repeat: usize,
    /// Wait after each key.
    pub gap_ms: u64,
    pub then: Then,
    /// Type into the password box instead.
    pub password: bool,
}

const DEFAULT: Scenario =
    Scenario { name: "", keys: "", expected: "", repeat: 1, gap_ms: 5, then: Then::Nothing, password: false };

const SLIPS: &str = "teh wrod is here becuase i recieve thier note. ";
const FIXED: &str = "the word is here because I receive their note. ";

/// Use the built-in network.
pub const GRAMMAR_SCENARIOS: &[Scenario] = &[
    Scenario {
        name: "grammar uses the sentence",
        keys: "yo creo que esto es un apuesta segura ",
        expected: "Yo creo que esto es una apuesta segura ",
        then: Then::AcceptHint { unchanged: "yo creo que esto es un apuesta segura " },
        ..DEFAULT
    },
    Scenario {
        name: "grammar and punctuation in English",
        keys: "she go to the store yesterday and buyed two apple ",
        expected: "She went to the store yesterday and bought two apples ",
        then: Then::AcceptHint { unchanged: "she go to the store yesterday and buyed two apple " },
        ..DEFAULT
    },
    Scenario {
        name: "grammar in a long text",
        keys: LONG,
        expected: LONG_FIXED,
        then: Then::AcceptHint { unchanged: LONG_AS_TYPED },
        gap_ms: 2,
        ..DEFAULT
    },
    Scenario {
        name: "no grammar hint for informal text",
        keys: "Honestly, I kinda like it, but idk if it's worth the money. ",
        expected: "Honestly, I kinda like it, but idk if it's worth the money. ",
        then: Then::NoHint,
        ..DEFAULT
    },
    Scenario {
        name: "no grammar hint in a password box",
        keys: "she go to the store ",
        expected: "she go to the store ",
        then: Then::NoHint,
        password: true,
        ..DEFAULT
    },
];

const LONG: &str = "hola que tal, te escribo por que ayer hable con mi hermano sobre el viaje que qeuremos hacer en verano y la verdad esque no sabemos a donde ir porque el quiere ir ala playa pero yo prefiero la montaña ya que hace menos calor ";
const LONG_AS_TYPED: &str = "hola que tal, te escribo por que ayer hable con mi hermano sobre el viaje que queremos hacer en verano y la verdad es que no sabemos a donde ir porque el quiere ir ala playa pero yo prefiero la montaña ya que hace menos calor ";
const LONG_FIXED: &str = "Hola. ¿Qué tal? Te escribo por que ayer hablé con mi hermano sobre el viaje que queremos hacer en verano y la verdad es que no sabemos a donde ir porque él quiere ir a la playa pero yo prefiero la montaña ya que hace menos calor ";

pub const SCENARIOS: &[Scenario] = &[
    Scenario { name: "fixes, no delay between keys", keys: SLIPS, expected: FIXED, repeat: 4, gap_ms: 0, ..DEFAULT },
    Scenario { name: "fixes, 1 ms between keys", keys: SLIPS, expected: FIXED, repeat: 4, gap_ms: 1, ..DEFAULT },
    Scenario { name: "fixes, 20 ms between keys", keys: SLIPS, expected: FIXED, gap_ms: 20, ..DEFAULT },
    Scenario {
        name: "keeps capital at sentence start",
        keys: "Teh cat. Teh dog ",
        expected: "The cat. The dog ",
        ..DEFAULT
    },
    Scenario { name: "backspace restores the original", keys: "open teh \u{8}", expected: "open teh ", ..DEFAULT },
    // Relies on the backspace in the scenario above. The filter "restore" runs both.
    Scenario {
        name: "restored word stays restored",
        keys: "open teh and teh ",
        expected: "open teh and teh ",
        ..DEFAULT
    },
    Scenario {
        name: "backspace into previous word",
        keys: "becuase x\u{8}\u{8}\u{8}e ",
        expected: "because ",
        ..DEFAULT
    },
    Scenario {
        name: "leaves addresses alone",
        keys: "see www.exmaple.com and teh@exmaple.com ok ",
        expected: "see www.exmaple.com and teh@exmaple.com ok ",
        ..DEFAULT
    },
    Scenario {
        name: "never touches a password box",
        keys: "wrod becuase ",
        expected: "wrod becuase ",
        password: true,
        ..DEFAULT
    },
    Scenario {
        name: "fixes Spanish accents",
        keys: "manana tambien voy a la estacion ",
        expected: "mañana también voy a la estación ",
        ..DEFAULT
    },
    Scenario {
        name: "moves a space that came early",
        keys: "por ejemplo yo ahora estoy escribiend opero me he equivocado ",
        expected: "por ejemplo yo ahora estoy escribiendo pero me he equivocado ",
        ..DEFAULT
    },
    Scenario {
        name: "hint offers a wrong word",
        keys: "i got a letter form my friend ",
        expected: "I got a letter from my friend ",
        then: Then::AcceptHint { unchanged: "I got a letter form my friend " },
        ..DEFAULT
    },
    Scenario {
        name: "hint chooses Spanish accents from context",
        keys: "no se que hacer, creo que esta mas cansado que tu.",
        expected: "no sé qué hacer, creo que está más cansado que tú.",
        then: Then::AcceptHint { unchanged: "no se que hacer, creo que esta mas cansado que tu." },
        ..DEFAULT
    },
    Scenario {
        name: "hint moves a space beside a typo",
        keys: "vale esto es un apreuba para ver si funciona ",
        expected: "vale esto es una prueba para ver si funciona ",
        then: Then::AcceptHint { unchanged: "vale esto es un apreuba para ver si funciona " },
        ..DEFAULT
    },
    Scenario {
        name: "hint goes away when typing goes on",
        keys: "i got a letter form my friend",
        expected: "I got a letter form my friends",
        then: Then::TypeOn('s'),
        ..DEFAULT
    },
    Scenario {
        name: "no hint for correct text",
        keys: "please fill in the form ",
        expected: "please fill in the form ",
        then: Then::NoHint,
        ..DEFAULT
    },
    Scenario {
        name: "no hint in a password box",
        keys: "i got a letter form my friend ",
        expected: "i got a letter form my friend ",
        then: Then::NoHint,
        password: true,
        ..DEFAULT
    },
];
