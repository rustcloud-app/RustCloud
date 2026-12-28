//! Approved RustCloud logo and unified monochrome SVG icon catalog (`16×16`, 1.4px stroke).

use rune::Icon;

/// Exact user-authored final RustCloud logo (`design/logo.svg`), tinted via `currentColor`.
/// Tightly centered on the actual path bounds (`x: 83..1015, y: 291..805`).
pub static LOGO: Icon = Icon {
    name: "rustcloud-logo",
    view: 932.0,
    body: r#"<g transform="translate(-82.93 -82.0)"><path d="M684.01 292.5C687.89 306.5 691.76 320.5 695.63 334.5C701.4 337.44 708.17 338.83 714.21 341.36C720.73 344.09 726.88 347.9 733.5 350.28C746.17 342.97 758.83 335.66 771.5 328.35C783.29 340.07 795.08 351.78 806.86 363.5C804.91 371.5 795.22 383.67 790.68 391.22C789.07 393.9 785.82 397.58 785.3 400.69C784.69 404.42 788.62 409.07 790.25 412.26C792.45 416.54 794.44 420.95 796.03 425.5C797.75 430.46 798.74 436.05 801.5 440.5C815.46 443.98 829.42 447.46 843.37 450.94C843.37 465.12 843.37 479.31 843.37 493.5C853.8 496.19 865.01 495.59 876.01 498.5C909.7 507.41 940.41 527.11 961.35 555.17C1014.77 626.74 997.11 731.72 920.72 779.22C911.67 784.85 902.44 790.24 892.36 793.81C859.67 805.41 831.45 803.23 797.5 803.3C753.5 803.39 709.5 803.28 665.5 803.33C569.17 803.42 472.83 803.05 376.5 803.3C343.5 803.38 310.5 803.33 277.5 803.3C259.2 803.28 240.78 803.93 222.5 803.13C138.52 799.45 83.09 713.42 109.24 634.67C119.25 604.51 141.81 578.31 169.6 563.07C180.79 556.93 192.87 553.51 205.08 550.17C205.08 541.68 205.08 533.18 205.08 524.69C215.89 521.91 226.69 519.13 237.5 516.35C239.67 512.05 240.49 507.21 242.28 502.73C244.49 497.17 247.66 492.01 249.94 486.5C244.42 476.83 238.89 467.17 233.36 457.5C235 453.72 238.63 450.95 241.54 448.04C247.36 442.23 253.26 434.37 260.5 430.38C270.17 435.98 279.83 441.58 289.5 447.19C299.17 443.13 308.83 439.06 318.5 435C321.5 424.15 324.5 413.3 327.5 402.46C340.17 402.46 352.83 402.46 365.5 402.46C368.26 413.14 371.02 423.82 373.78 434.5C383.69 438.7 393.59 442.89 403.5 447.09C413.17 441.5 422.83 435.91 432.5 430.32C439.19 434.38 444.84 441.61 450.22 447.27C453.34 450.55 456.99 453.53 459.16 457.5C453.68 467.17 448.2 476.83 442.72 486.5C444.86 491.94 447.99 496.95 450.16 502.39C451.78 506.46 452.67 510.84 454.5 514.78C461.45 507.2 465.67 503.57 475.31 499.5C475.31 483.5 475.31 467.5 475.31 451.5C486.82 444.4 505.63 446.31 517.5 439.87C520.26 432.87 522.17 425.59 525.15 418.63C527.64 412.83 531.11 407.38 533.31 401.5C526.21 388.83 519.11 376.17 512 363.5C517.8 355.04 526.34 348.29 533.5 341.01C537.71 336.73 542.16 331.25 547.5 328.45C560.17 335.71 572.83 342.96 585.5 350.22C592.45 347.19 599.03 343.33 606.1 340.58C611.62 338.43 617.9 337.27 623.09 334.5C626.79 320.5 630.49 306.5 634.19 292.5C642.67 290.59 652.78 291.61 661.5 291.66C668.79 291.7 676.91 290.99 684.01 292.5ZM654.66 410.44C646.44 411.02 638.77 413.25 631.36 416.82C623.11 420.8 615.51 426.05 609.58 433.09C579.81 468.46 594.74 519.97 636.56 536.91C645.26 540.44 655.2 541.52 664.5 540.8C701.95 537.92 730.13 501.37 723.84 464.53C719.88 441.29 703.52 423.1 682.05 414.47C673.37 410.99 663.96 409.78 654.66 410.44ZM337.67 494.36C331.19 495.39 325.4 497.91 319.87 501.38C283.23 524.44 290.63 581.09 332.81 592.6C339.62 594.45 346.53 594.95 353.5 593.89C372.6 590.99 389.25 577.09 394.67 558.27C402.21 532.05 386.57 501.77 359.38 495.27C352.39 493.6 344.77 493.22 337.67 494.36ZM506.73 580.42C487.35 582.83 489.96 603.43 489.97 617.5C489.99 654.17 490.06 690.83 489.97 727.5C489.96 733.05 489.32 738.97 490.15 744.47C491.53 753.7 500.35 760.47 509.5 760.17C529.73 759.52 528.26 739.89 528.22 725.5C528.11 688.17 528.2 650.83 528.16 613.5C528.15 607.45 529.07 600.59 527.71 594.66C525.67 585.77 515.52 579.32 506.73 580.42ZM658.61 600.27C642.15 603.38 643.72 621.88 643.64 634.5C643.43 666.49 643.68 698.51 643.79 730.5C643.84 744.87 644.41 760.5 663.5 759.92C682.47 759.35 682.06 742.57 682.08 728.5C682.14 702.5 682.19 676.5 681.99 650.5C681.9 639.38 683.44 626.43 681.76 615.55C680.13 604.91 668.76 598.35 658.61 600.27ZM429.75 638.44C420.96 639.35 414.21 646.85 413.3 655.53C411.54 672.47 413.07 692.27 413.1 709.5C413.11 719.86 411.68 734.62 413.29 744.44C414.8 753.7 423.41 760.08 432.5 759.94C441.58 759.79 449.4 753.61 450.84 744.47C451.71 738.96 451.25 733.07 451.32 727.5C451.48 714.5 451.28 701.5 451.27 688.5C451.26 677.8 452.97 662.75 450.72 652.61C448.62 643.13 439.09 637.47 429.75 638.44ZM583.61 638.38C575.42 639.18 568.1 646.34 567.02 654.5C566.37 659.4 566.8 664.56 566.79 669.5C566.76 680.17 566.81 690.83 566.82 701.5C566.82 711.5 566.69 721.5 566.81 731.5C566.87 735.77 566.54 740.24 567.2 744.47C568.63 753.69 577.36 760.39 586.5 760.05C595.5 759.72 603.31 753.49 604.75 744.44C605.47 739.89 605.08 735.1 605.12 730.5C605.19 720.5 605.11 710.5 605.12 700.5C605.13 689.5 605.25 678.5 605.13 667.5C605.07 662.95 605.43 658.21 604.64 653.72C602.87 643.79 593.44 637.42 583.61 638.38ZM734.79 658.39C727.45 660.11 722.07 666.09 720.96 673.5C718.93 687.01 720.51 706.42 720.53 720.5C720.55 728.66 719.04 738.38 721.26 746.3C723.69 754.98 732.68 760.71 741.5 760.06C749.12 759.49 755.9 753.79 758.09 746.51C760.12 739.75 758.91 731.49 758.95 724.5C759 712.83 758.98 701.17 758.92 689.5C758.89 683.36 759.69 676.5 757.87 670.56C754.92 660.88 744.24 656.18 734.79 658.39ZM350.59 677.26C344.53 678.68 339.16 683.78 337.24 689.68C335.22 695.85 336.21 703.09 336.12 709.5C336.03 716.17 336.12 722.83 336.15 729.5C336.16 734.32 335.63 739.43 336.44 744.2C338.15 754.19 347.59 760.97 357.5 759.99C363.84 759.37 370.14 755.17 372.77 749.28C375.66 742.8 374.46 734.54 374.49 727.64C374.53 717.64 375.88 698.87 373.46 690.09C370.73 680.19 360.38 674.97 350.59 677.26Z" fill="currentColor" fill-rule="evenodd"/></g>"#,
};

pub static HOME: Icon = Icon {
    name: "home",
    view: 16.0,
    body: r#"<path d="M2.5 6.8 8 2.4l5.5 4.4V13a1 1 0 0 1-1 1h-3v-3.8a1 1 0 0 0-1-1h-1a1 1 0 0 0-1 1V14h-3a1 1 0 0 1-1-1V6.8Z" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static TRENDS: Icon = Icon {
    name: "trends",
    view: 16.0,
    body: r#"<path d="M2.5 11.5 6.2 7.8l2.5 2.4 4.8-5.4" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" fill="none"/><path d="M10.4 4.8h3.1v3.1" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static FEED: Icon = Icon {
    name: "feed",
    view: 16.0,
    body: r#"<path d="M2 8h2l1.6-4.2L8.2 12l2-5.4L11.6 8H14" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static LIBRARY: Icon = Icon {
    name: "library",
    view: 16.0,
    body: r#"<path d="M3 3v10M6.5 3v10M10 3.4l3 9.4" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" fill="none"/>"#,
};

pub static DISC: Icon = Icon {
    name: "disc",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="5.6" stroke="currentColor" stroke-width="1.35" fill="none"/><circle cx="8" cy="8" r="1.6" stroke="currentColor" stroke-width="1.3" fill="none"/>"#,
};

pub static SETTINGS: Icon = Icon {
    name: "settings",
    view: 16.0,
    body: r#"<path d="M6.65 2.1h2.7l.35 1.85a4.6 4.6 0 0 1 1.15.66l1.76-.62 1.35 2.34-1.42 1.22c.06.29.06.61 0 .9l1.42 1.22-1.35 2.34-1.76-.62c-.35.27-.74.5-1.15.66L9.35 13.9h-2.7l-.35-1.85a4.6 4.6 0 0 1-1.15-.66l-1.76.62-1.35-2.34 1.42-1.22a4.4 4.4 0 0 1 0-.9L2.04 6.33l1.35-2.34 1.76.62c.35-.27.74-.5 1.15-.66L6.65 2.1Z" stroke="currentColor" stroke-width="1.25" stroke-linejoin="round" fill="none"/><circle cx="8" cy="8" r="2.0" stroke="currentColor" stroke-width="1.25" fill="none"/>"#,
};

pub static SIDEBAR: Icon = Icon {
    name: "sidebar",
    view: 16.0,
    body: r#"<rect x="2" y="2.5" width="12" height="11" rx="2" stroke="currentColor" stroke-width="1.35" fill="none"/><path d="M6 2.5v11" stroke="currentColor" stroke-width="1.35"/>"#,
};

pub static BACK: Icon = Icon {
    name: "back",
    view: 16.0,
    body: r#"<path d="M9.8 3.6 5.4 8l4.4 4.4" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static FORWARD: Icon = Icon {
    name: "forward",
    view: 16.0,
    body: r#"<path d="M6.2 3.6 10.6 8l-4.4 4.4" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static SEARCH: Icon = Icon {
    name: "search",
    view: 16.0,
    body: r#"<circle cx="7.1" cy="7.1" r="4.4" stroke="currentColor" stroke-width="1.35" fill="none"/><path d="m10.4 10.4 3.1 3.1" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>"#,
};

pub static HEART_LINE: Icon = Icon {
    name: "heart-line",
    view: 16.0,
    body: r#"<path d="M8 13.2s-5.2-3.1-5.2-6.6A2.9 2.9 0 0 1 8 4.8a2.9 2.9 0 0 1 5.2 1.8c0 3.5-5.2 6.6-5.2 6.6Z" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round" fill="none"/>"#,
};

pub static HEART_FILL: Icon = Icon {
    name: "heart-fill",
    view: 16.0,
    body: r#"<path d="M8 13.3s-5.3-3.1-5.3-6.7A2.95 2.95 0 0 1 8 4.8a2.95 2.95 0 0 1 5.3 1.8c0 3.6-5.3 6.7-5.3 6.7Z" fill="currentColor"/>"#,
};

pub static THUMBS_DOWN: Icon = Icon {
    name: "thumbs-down",
    view: 16.0,
    body: r#"<rect x="2" y="3.2" width="2.7" height="6.2" rx="0.9" stroke="currentColor" stroke-width="1.35" fill="none"/><path d="M4.7 3.7h5.85a1.55 1.55 0 0 1 1.51 1.2l.82 3.5a1.45 1.45 0 0 1-1.41 1.78H8.55l.46 2.18a1.15 1.15 0 0 1-1.12 1.39h-.14a.95.95 0 0 1-.87-.57L4.7 8.9" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static PLAY: Icon = Icon {
    name: "play",
    view: 16.0,
    body: r#"<path d="M5.6 3.4 12.8 8l-7.2 4.6V3.4Z" fill="currentColor"/>"#,
};

pub static PAUSE: Icon = Icon {
    name: "pause",
    view: 16.0,
    body: r#"<rect x="4.3" y="3.2" width="2.6" height="9.6" rx="0.8" fill="currentColor"/><rect x="9.1" y="3.2" width="2.6" height="9.6" rx="0.8" fill="currentColor"/>"#,
};

pub static PREV: Icon = Icon {
    name: "prev",
    view: 16.0,
    body: r#"<rect x="3" y="3.5" width="1.6" height="9" rx="0.6" fill="currentColor"/><path d="M12.5 3.6 5.8 8l6.7 4.4V3.6Z" fill="currentColor"/>"#,
};

pub static NEXT: Icon = Icon {
    name: "next",
    view: 16.0,
    body: r#"<rect x="11.4" y="3.5" width="1.6" height="9" rx="0.6" fill="currentColor"/><path d="M3.5 3.6 10.2 8l-6.7 4.4V3.6Z" fill="currentColor"/>"#,
};

pub static SHUFFLE: Icon = Icon {
    name: "shuffle",
    view: 16.0,
    body: r#"<path d="M2.2 4.6h2.2l5.6 6.8h3.8M11.8 9.4l2 2-2 2M2.2 11.4h2.2l1.8-2.2M10 4.6h3.8m-2-2 2 2-2 2" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static REPEAT: Icon = Icon {
    name: "repeat",
    view: 16.0,
    body: r#"<path d="M3 6.5V5a1.5 1.5 0 0 1 1.5-1.5h8.2M10.8 1.9l1.9 1.6-1.9 1.6M13 9.5V11a1.5 1.5 0 0 1-1.5 1.5H3.3m1.9-1.6-1.9 1.6 1.9 1.6" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static VOLUME: Icon = Icon {
    name: "volume",
    view: 16.0,
    body: r#"<path d="M2.5 6.4h2.4l3-2.6v8.4l-3-2.6H2.5V6.4Z" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round" fill="none"/><path d="M10.7 5.7a3.2 3.2 0 0 1 0 4.6M12.6 3.9a5.8 5.8 0 0 1 0 8.2" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" fill="none"/>"#,
};

pub static QUEUE: Icon = Icon {
    name: "queue",
    view: 16.0,
    body: r#"<path d="M2.5 4h7.5M2.5 8h7.5M2.5 12h4.8M11.8 8.6l2.2 1.8-2.2 1.8V8.6Z" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static DOWNLOAD: Icon = Icon {
    name: "download",
    view: 16.0,
    body: r#"<path d="M8 2.6v7.8M5 7.4l3 3 3-3M2.8 10.8v1.5a1.2 1.2 0 0 0 1.2 1.2h8a1.2 1.2 0 0 0 1.2-1.2v-1.5" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static CLOSE: Icon = Icon {
    name: "close",
    view: 16.0,
    // Closed non-self-intersecting X polygon so SVG even-odd fill never punches a hole at (8,8).
    body: r#"<path d="M4.66 3.74 8 7.08l3.34-3.34a.65.65 0 1 1 .92.92L8.92 8l3.34 3.34a.65.65 0 1 1-.92.92L8 8.92l-3.34 3.34a.65.65 0 1 1-.92-.92L7.08 8 3.74 4.66a.65.65 0 1 1 .92-.92Z" fill="currentColor"/>"#,
};

pub static REFRESH: Icon = Icon {
    name: "refresh",
    view: 16.0,
    body: r#"<path d="M13 8a5 5 0 1 1-1.35-3.42M13 2.7v2.9h-2.9" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static WIN_MIN: Icon = Icon {
    name: "win-min",
    view: 12.0,
    body: r#"<path d="M2.5 6h7" stroke="currentColor" stroke-width="1.15" stroke-linecap="round" fill="none"/>"#,
};

pub static WIN_MAX: Icon = Icon {
    name: "win-max",
    view: 12.0,
    body: r#"<rect x="2.5" y="2.5" width="7" height="7" rx="1.2" stroke="currentColor" stroke-width="1.15" fill="none"/>"#,
};

pub static WIN_CLOSE: Icon = Icon {
    name: "win-close",
    view: 12.0,
    // Closed non-self-intersecting X outline (1.15 stroke weight) so Rune's even-odd SVG fill never punches a center hole.
    body: r#"<path d="M3.21 2.39 6 5.19l2.79-2.8a.575.575 0 1 1 .81.81L6.81 6l2.79 2.8a.575.575 0 1 1-.81.81L6 6.81l-2.79 2.8a.575.575 0 1 1-.81-.81L5.19 6 2.4 3.2a.575.575 0 1 1 .81-.81Z" fill="currentColor"/>"#,
};

pub static COMMENT: Icon = Icon {
    name: "comment",
    view: 16.0,
    body: r#"<path d="M2.5 3.2h11v7.4H6.8L4 13v-2.4H2.5V3.2Z" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round" fill="none"/>"#,
};

pub static SPARK: Icon = Icon {
    name: "spark",
    view: 16.0,
    body: r#"<path d="M8 1.8l1.6 4.6L14.2 8l-4.6 1.6L8 14.2 6.4 9.6 1.8 8l4.6-1.6L8 1.8Z" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round" fill="none"/>"#,
};

pub static RADIO: Icon = Icon {
    name: "radio",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="1.5" fill="currentColor"/><path d="M5.2 10.8a4 4 0 0 1 0-5.6M10.8 5.2a4 4 0 0 1 0 5.6M3 13a7.1 7.1 0 0 1 0-10M13 3a7.1 7.1 0 0 1 0 10" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" fill="none"/>"#,
};

pub static PLUS: Icon = Icon {
    name: "plus",
    view: 16.0,
    body: r#"<path d="M8 3v10M3 8h10" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>"#,
};

pub static GLOBE: Icon = Icon {
    name: "globe",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="5.5" stroke="currentColor" stroke-width="1.35" fill="none"/><path d="M2.5 8h11M8 2.5c1.6 1.7 2.4 3.5 2.4 5.5S9.6 11.8 8 13.5M8 2.5C6.4 4.2 5.6 6 5.6 8s.8 3.8 2.4 5.5" stroke="currentColor" stroke-width="1.3" fill="none"/>"#,
};

pub static EXTERNAL: Icon = Icon {
    name: "external",
    view: 16.0,
    body: r#"<path d="M9.5 2.5h4v4M13.3 2.7L7.5 8.5M12.2 8.8v3.2a1.2 1.2 0 0 1-1.2 1.2H3.8a1.2 1.2 0 0 1-1.2-1.2V4.8a1.2 1.2 0 0 1 1.2-1.2H7" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static LOCK: Icon = Icon {
    name: "lock",
    view: 16.0,
    body: r#"<rect x="3.2" y="7" width="9.6" height="6.5" rx="1.5" stroke="currentColor" stroke-width="1.35" fill="none"/><path d="M5.5 7V5a2.5 2.5 0 0 1 5 0v2" stroke="currentColor" stroke-width="1.35" fill="none"/>"#,
};

pub static USER: Icon = Icon {
    name: "user",
    view: 16.0,
    body: r#"<circle cx="8" cy="5.5" r="2.6" stroke="currentColor" stroke-width="1.35" fill="none"/><path d="M3 13.2c.6-2.4 2.6-3.7 5-3.7s4.4 1.3 5 3.7" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" fill="none"/>"#,
};

pub static LINK: Icon = Icon {
    name: "link",
    view: 16.0,
    body: r#"<path d="M6.8 9.2a2.6 2.6 0 0 0 3.7 0l2-2a2.6 2.6 0 0 0-3.7-3.7l-.9.9M9.2 6.8a2.6 2.6 0 0 0-3.7 0l-2 2a2.6 2.6 0 0 0 3.7 3.7l.9-.9" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" fill="none"/>"#,
};

pub static PLAYLIST_ICON: Icon = Icon {
    name: "playlist",
    view: 16.0,
    body: r#"<path d="M2.5 4h11M2.5 7.5h11M2.5 11h6.5" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" fill="none"/><circle cx="11.8" cy="11.8" r="1.8" stroke="currentColor" stroke-width="1.3" fill="none"/>"#,
};

pub static PLAYLIST_ADD: Icon = Icon {
    name: "playlist-add",
    view: 16.0,
    body: r#"<path d="M2.5 4h10M2.5 7.5h10M2.5 11h5.5M12 9.2v4.6M9.7 11.5h4.6" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" fill="none"/>"#,
};

pub static CHECK: Icon = Icon {
    name: "check",
    view: 16.0,
    body: r#"<path d="M3.4 8.4 6.6 11.6 12.6 4.8" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static CHEVRON_DOWN: Icon = Icon {
    name: "chevron-down",
    view: 16.0,
    body: r#"<path d="M4.2 6.2 8 10l3.8-3.8" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static TRASH: Icon = Icon {
    name: "trash",
    view: 16.0,
    body: r#"<path d="M2.8 4.4h10.4M6 4.4V3.1h4v1.3M4.4 4.4l.6 8.4h6l.6-8.4" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static BOLT: Icon = Icon {
    name: "bolt",
    view: 16.0,
    body: r#"<path d="M8.8 2 3.2 9h4.4l-.8 5 5.6-7H8l.8-5Z" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round" fill="none"/>"#,
};

pub static KEYBOARD: Icon = Icon {
    name: "keyboard",
    view: 16.0,
    body: r#"<rect x="2" y="3.5" width="12" height="9" rx="1.8" stroke="currentColor" stroke-width="1.35" fill="none"/><path d="M5 6.8h.01M8 6.8h.01M11 6.8h.01M5 9.6h6" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>"#,
};

pub static DATABASE: Icon = Icon {
    name: "database",
    view: 16.0,
    body: r#"<ellipse cx="8" cy="4.2" rx="5" ry="2" stroke="currentColor" stroke-width="1.35" fill="none"/><path d="M3 4.2v3.8c0 1.1 2.2 2 5 2s5-.9 5-2V4.2M3 8v3.8c0 1.1 2.2 2 5 2s5-.9 5-2V8" stroke="currentColor" stroke-width="1.35" fill="none"/>"#,
};

pub static PALETTE: Icon = Icon {
    name: "palette",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="5.5" stroke="currentColor" stroke-width="1.35" fill="none"/><path d="M8 2.5a5.5 5.5 0 0 0 0 11V2.5Z" fill="currentColor" fill-opacity="0.32"/>"#,
};

pub static LYRICS: Icon = Icon {
    name: "lyrics",
    view: 16.0,
    body: r#"<path d="M3 4.2h10M3 7.8h8.2M3 11.4h5.6" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/><circle cx="12.2" cy="11.4" r="1.6" fill="currentColor"/>"#,
};

pub static SPLIT: Icon = Icon {
    name: "split",
    view: 16.0,
    body: r#"<path d="M2.5 4.2h11M2.5 11.8h11M2.5 8h2.6M6.7 8h2.6M10.9 8h2.6" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" fill="none"/>"#,
};

pub static EDIT: Icon = Icon {
    name: "edit",
    view: 16.0,
    body: r#"<path d="M11.3 2.7a1.4 1.4 0 0 1 2 2L5.6 12.4 2.7 13.3l.9-2.9 7.7-7.7Z" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static REPOST: Icon = Icon {
    name: "repost",
    view: 16.0,
    body: r#"<path d="M3 6.2V5a1.5 1.5 0 0 1 1.5-1.5h7.2M9.8 1.8l2 1.7-2 1.7M13 9.8V11a1.5 1.5 0 0 1-1.5 1.5H4.3M6.2 14.2l-2-1.7 2-1.7" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static UPLOAD: Icon = Icon {
    name: "upload",
    view: 16.0,
    body: r#"<path d="M8 10.6V2.8M5 5.6 8 2.6l3 3M2.8 10.8v1.5a1.2 1.2 0 0 0 1.2 1.2h8a1.2 1.2 0 0 0 1.2-1.2v-1.5" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static UNDO: Icon = Icon {
    name: "undo",
    view: 16.0,
    body: r#"<path d="M5.2 4.2 2.4 7l2.8 2.8" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" fill="none"/><path d="M2.6 7h6.6a3.5 3.5 0 1 1 0 7H7.2" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" fill="none"/>"#,
};

pub static REDO: Icon = Icon {
    name: "redo",
    view: 16.0,
    body: r#"<path d="M10.8 4.2 13.6 7l-2.8 2.8" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" fill="none"/><path d="M13.4 7H6.8a3.5 3.5 0 1 0 0 7h2" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" fill="none"/>"#,
};

pub static SHARE: Icon = Icon {
    name: "share",
    view: 16.0,
    body: r#"<circle cx="12" cy="3.8" r="1.8" stroke="currentColor" stroke-width="1.3" fill="none"/><circle cx="4" cy="8" r="1.8" stroke="currentColor" stroke-width="1.3" fill="none"/><circle cx="12" cy="12.2" r="1.8" stroke="currentColor" stroke-width="1.3" fill="none"/><path d="m5.6 7.2 4.8-2.6M5.6 8.8l4.8 2.6" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>"#,
};

pub static EXPAND: Icon = Icon {
    name: "expand",
    view: 16.0,
    body: r#"<path d="M9.5 2.5h4v4M13.5 2.5 9.2 6.8M6.5 13.5h-4v-4M2.5 13.5l4.3-4.3" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static COLLAPSE: Icon = Icon {
    name: "collapse",
    view: 16.0,
    body: r#"<path d="M13.5 6.5h-4v-4M9.5 6.5l4-4M2.5 9.5h4v4M6.5 9.5l-4 4" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static BADGE: Icon = Icon {
    name: "badge",
    view: 16.0,
    body: r##"<path d="M8 1.5l1.9 1.1 2.2-.1 1 1.9 1.9 1.1-.1 2.2 1.1 1.9-1.1 1.9.1 2.2-1.9 1.1-1 1.9-2.2-.1L8 14.5l-1.9-1.1-2.2.1-1-1.9-1.9-1.1.1-2.2L1 8l1.1-1.9-.1-2.2 1.9-1.1 1-1.9 2.2.1L8 1.5z" fill="currentColor"/><path d="M5.4 8.1l1.8 1.8 3.5-3.6" stroke="#121212" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"##,
};

// Minimal placeholder disc glyph for tracks and square mix cards before real cover art loads.
pub static ART_COVER_DISC: Icon = Icon {
    name: "art-cover-disc",
    view: 160.0,
    body: r#"<circle cx="80" cy="80" r="62" stroke="currentColor" stroke-opacity="0.22" stroke-width="1.2" fill="none"/><circle cx="80" cy="80" r="44" stroke="currentColor" stroke-opacity="0.34" stroke-width="1.2" fill="none"/><circle cx="80" cy="80" r="26" stroke="currentColor" stroke-opacity="0.52" stroke-width="1.4" fill="none"/><circle cx="80" cy="80" r="8" fill="currentColor" fill-opacity="0.9"/>"#,
};
