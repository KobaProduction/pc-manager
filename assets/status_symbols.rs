#[derive(Clone, Copy, Debug)]
pub(crate) enum StatusSymbol {
    Quiet,
    Balanced,
    Turbo,
    Display,
    Microphone,
    MicrophoneMuted,
}

pub(crate) type Paths = &'static [&'static [(f32, f32)]];

// Both renderers use a 14-point coordinate space.
const QUIET: Paths = &[
    &[
        (1.5, 5.),
        (4.5, 5.),
        (7.5, 2.5),
        (7.5, 11.5),
        (4.5, 9.),
        (1.5, 9.),
        (1.5, 5.),
    ],
    &[(10., 5.), (11., 7.), (10., 9.)],
];

const BALANCED: Paths = &[
    &[(2., 4.), (12., 4.)],
    &[(2., 7.), (12., 7.)],
    &[(2., 10.), (12., 10.)],
    &[(5., 2.5), (5., 5.5)],
    &[(9., 5.5), (9., 8.5)],
    &[(6., 8.5), (6., 11.5)],
];

const TURBO: Paths = &[&[
    (8., 1.),
    (2., 8.),
    (6., 8.),
    (6., 13.),
    (12., 5.),
    (8., 5.),
    (8., 1.),
]];

const DISPLAY: Paths = &[
    &[(1., 2.), (13., 2.), (13., 10.), (1., 10.), (1., 2.)],
    &[(7., 10.), (7., 13.)],
    &[(4., 13.), (10., 13.)],
];

const MICROPHONE: Paths = &[
    &[
        (5., 8.),
        (5., 3.),
        (6., 2.),
        (8., 2.),
        (9., 3.),
        (9., 8.),
        (8., 9.),
        (6., 9.),
        (5., 8.),
    ],
    &[
        (3., 7.),
        (3., 9.),
        (5., 11.),
        (9., 11.),
        (11., 9.),
        (11., 7.),
    ],
    &[(7., 11.), (7., 13.)],
];

const MICROPHONE_MUTED: Paths = &[
    &[(5., 5.), (5., 3.), (6., 2.), (8., 2.), (9., 3.), (9., 8.)],
    &[(3., 7.), (3., 9.), (5., 11.), (9., 11.)],
    &[(7., 11.), (7., 13.)],
    &[(1., 2.), (13., 13.)],
];

impl StatusSymbol {
    pub(crate) const fn paths(self) -> Paths {
        match self {
            Self::Quiet => QUIET,
            Self::Balanced => BALANCED,
            Self::Turbo => TURBO,
            Self::Display => DISPLAY,
            Self::Microphone => MICROPHONE,
            Self::MicrophoneMuted => MICROPHONE_MUTED,
        }
    }
}
