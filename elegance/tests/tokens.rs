// Design tokens (include/elg/tokens.h): token sets, reading tokens by name and replacing them. No
// display is needed: environments are made and read directly. A call that Elegance refuses with a
// usage error panics, as the crate's other calls do.

use std::panic::{catch_unwind, AssertUnwindSafe};

use elegance::prelude::*;

fn environment(scheme: ColorScheme) -> EnvironmentValues {
    let mut environment = EnvironmentValues::new();
    environment.set::<ColorSchemeKey>(scheme);
    environment
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-4
}

fn same(color: Color, red: u8, green: u8, blue: u8) -> bool {
    close(color.r, red as f32 / 255.0) && close(color.g, green as f32 / 255.0) && close(color.b, blue as f32 / 255.0)
}

/// The message of the panic that `f` ends in: Elegance's usage error. Fails if `f` doesn't panic.
fn refused(f: impl FnOnce()) -> String {
    let payload = catch_unwind(AssertUnwindSafe(f)).expect_err("the call should have been refused");
    let message = payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
        .unwrap_or_default();
    assert!(message.starts_with("elegance: "), "not Elegance's error: {message:?}");
    message
}

#[test]
fn the_default_tokens_are_read_in_both_color_schemes() {
    let light = environment(ColorScheme::Light);
    let dark = environment(ColorScheme::Dark);

    assert!(same(light.token_color("color.accent"), 0x00, 0x66, 0xFF));
    assert!(same(dark.token_color("color.accent"), 0x22, 0x79, 0xFB));

    assert_eq!(light.token_number("spacing.8"), 8.0);
    assert_eq!(dark.token_number("spacing.8"), 8.0);
    assert_eq!(light.token_font_weight("font.weight.bold"), 700);

    // A fill reads as the one color that its layers make: black at 0.6 in light, white in dark.
    let secondary = light.token_color("color.text_secondary");
    assert!(same(secondary, 0, 0, 0) && close(secondary.a, 0.6), "{secondary:?}");
    let secondary = dark.token_color("color.text_secondary");
    assert!(same(secondary, 255, 255, 255) && close(secondary.a, 0.6), "{secondary:?}");
    assert_eq!(light.token_number("opacity.inactive_content"), 0.8);

    let card = light.token_shadow("shadow.card");
    assert!(close(card.x, 3.0) && close(card.y, 3.0) && close(card.blur, 10.0), "{card:?}");
    assert!(same(card.color, 0, 0, 0) && close(card.opacity, 0.08), "{card:?}");
}

#[test]
fn reading_a_token_that_is_not_there_or_is_of_another_kind_is_refused() {
    let environment = environment(ColorScheme::Light);
    refused(|| {
        environment.token_color("color.no_such_token");
    });
    // A token of another kind than the reader's.
    refused(|| {
        environment.token_number("color.accent");
    });
    refused(|| {
        environment.token_color("spacing.8");
    });
    refused(|| {
        environment.token_font_weight("spacing.8");
    });
    refused(|| {
        environment.token_shadow("spacing.8");
    });
    // A refused read is not sticky.
    assert_eq!(environment.token_number("spacing.8"), 8.0);
}

#[test]
fn a_token_set_takes_every_kind_for_one_color_scheme_or_for_each() {
    let mut set = TokenSet::new();
    set.color("app.color", Color::rgb(1, 2, 3))
        .color_pair("app.color_pair", Color::rgb(10, 20, 30), Color::rgb(40, 50, 60))
        .fill("app.fill", &[FillLayer::new(Color::rgb(255, 0, 0))])
        .fill_pair(
            "app.fill_pair",
            &[FillLayer::new(Color::rgb(255, 255, 255))],
            &[FillLayer::new(Color::rgb(0, 0, 0)), FillLayer { color: Color::rgb(255, 255, 255), opacity: 0.5 }],
        )
        .opacity("app.opacity", 0.25)
        .opacity_pair("app.opacity_pair", 0.5, 0.75)
        .length("app.length", 12.0)
        .length_pair("app.length_pair", 12.0, 14.0)
        .font_size("app.font_size", 15.0)
        .font_size_pair("app.font_size_pair", 15.0, 17.0)
        .font_weight("app.font_weight", 500)
        .font_weight_pair("app.font_weight_pair", 400, 600)
        .shadow("app.shadow", TokenShadow { x: 1.0, y: 2.0, blur: 3.0, color: Color::BLACK, opacity: 0.5 })
        .shadow_pair(
            "app.shadow_pair",
            TokenShadow { x: 1.0, ..TokenShadow::default() },
            TokenShadow { x: 4.0, ..TokenShadow::default() },
        );

    let mut light = environment(ColorScheme::Light);
    let mut dark = environment(ColorScheme::Dark);
    light.set_tokens(&set);
    dark.set_tokens(&set);

    assert!(same(light.token_color("app.color"), 1, 2, 3));
    assert!(same(dark.token_color("app.color"), 1, 2, 3));
    assert!(same(light.token_color("app.color_pair"), 10, 20, 30));
    assert!(same(dark.token_color("app.color_pair"), 40, 50, 60));
    assert!(same(light.token_color("app.fill"), 255, 0, 0));
    assert!(same(light.token_color("app.fill_pair"), 255, 255, 255));
    // The dark fill is white at half opacity over black: mid grey.
    let grey = dark.token_color("app.fill_pair");
    assert!(close(grey.r, 0.5) && close(grey.g, 0.5) && close(grey.b, 0.5), "{grey:?}");
    assert_eq!(light.token_number("app.opacity"), 0.25);
    assert_eq!(dark.token_number("app.opacity"), 0.25);
    assert_eq!((light.token_number("app.opacity_pair"), dark.token_number("app.opacity_pair")), (0.5, 0.75));
    assert_eq!(light.token_number("app.length"), 12.0);
    assert_eq!((light.token_number("app.length_pair"), dark.token_number("app.length_pair")), (12.0, 14.0));
    assert_eq!(light.token_number("app.font_size"), 15.0);
    assert_eq!((light.token_number("app.font_size_pair"), dark.token_number("app.font_size_pair")), (15.0, 17.0));
    assert_eq!(light.token_font_weight("app.font_weight"), 500);
    assert_eq!(
        (light.token_font_weight("app.font_weight_pair"), dark.token_font_weight("app.font_weight_pair")),
        (400, 600)
    );
    let shadow = light.token_shadow("app.shadow");
    assert!(close(shadow.x, 1.0) && close(shadow.y, 2.0) && close(shadow.blur, 3.0) && close(shadow.opacity, 0.5));
    assert!(close(light.token_shadow("app.shadow_pair").x, 1.0));
    assert!(close(dark.token_shadow("app.shadow_pair").x, 4.0));
}

#[test]
fn a_token_set_that_is_refused_stays_as_it_was() {
    let mut set = TokenSet::new();
    set.length("app.gap", 6.0);

    // Malformed names.
    refused(|| {
        set.length("App.Gap", 1.0);
    });
    refused(|| {
        set.length("app..gap", 1.0);
    });
    refused(|| {
        set.length("", 1.0);
    });
    // Neither a default token nor an app token.
    refused(|| {
        set.length("gap.small", 1.0);
    });
    // The same name twice.
    refused(|| {
        set.length("app.gap", 2.0);
    });
    // A default token with a value of another kind.
    refused(|| {
        set.color("spacing.8", Color::BLACK);
    });
    // Values out of range.
    refused(|| {
        set.opacity("app.o", 1.5);
    });
    refused(|| {
        set.font_weight("app.w", 50);
    });
    refused(|| {
        set.font_weight("app.w", 1000);
    });
    refused(|| {
        set.length("app.nan", f32::NAN);
    });
    refused(|| {
        set.fill("app.no_layers", &[]);
    });

    // Nothing of that was added, and the set still takes new tokens.
    set.length("app.other", 7.0);
    let mut environment = environment(ColorScheme::Light);
    environment.set_tokens(&set);
    assert_eq!(environment.token_number("app.gap"), 6.0);
    assert_eq!(environment.token_number("app.other"), 7.0);
    refused(|| {
        environment.token_number("app.o");
    });
    refused(|| {
        environment.token_font_weight("app.w");
    });
}

#[test]
fn a_set_replaces_default_tokens_and_the_others_keep_their_values() {
    let mut set = TokenSet::new();
    set.color_pair("color.accent", Color::rgb(255, 0, 0), Color::rgb(0, 255, 0));
    set.length("spacing.8", 9.0);

    let mut light = environment(ColorScheme::Light);
    let mut dark = environment(ColorScheme::Dark);
    let before = light.token_number("spacing.16");
    light.set_tokens(&set);
    dark.set_tokens(&set);
    assert!(same(light.token_color("color.accent"), 255, 0, 0));
    assert!(same(dark.token_color("color.accent"), 0, 255, 0));
    assert_eq!(light.token_number("spacing.8"), 9.0);
    assert_eq!(light.token_number("spacing.16"), before);

    // The nearest replacement counts, and a set can be applied again (it is copied).
    let mut nearer = TokenSet::new();
    nearer.length("spacing.8", 10.0);
    light.set_tokens(&nearer);
    light.set_tokens(&nearer);
    assert_eq!(light.token_number("spacing.8"), 10.0);
    assert!(same(light.token_color("color.accent"), 255, 0, 0));
}

#[test]
fn an_app_token_of_another_kind_than_outside_is_refused_and_nothing_is_set() {
    let mut first = TokenSet::new();
    first.length("app.size", 1.0);
    let mut other_kind = TokenSet::new();
    other_kind.color("app.size", Color::BLACK);
    other_kind.length("spacing.8", 99.0);

    let mut environment = environment(ColorScheme::Light);
    environment.set_tokens(&first);
    refused(|| environment.set_tokens(&other_kind));
    assert_eq!(environment.token_number("app.size"), 1.0);
    assert_eq!(environment.token_number("spacing.8"), 8.0);
}

#[test]
fn a_token_set_clones_and_the_copy_changes_on_its_own() {
    let mut set = TokenSet::new();
    set.length("app.a", 1.0);
    let mut copy = set.clone();
    copy.length("app.b", 2.0);

    let mut with_set = environment(ColorScheme::Light);
    with_set.set_tokens(&set);
    refused(|| {
        with_set.token_number("app.b");
    });
    let mut with_copy = environment(ColorScheme::Light);
    with_copy.set_tokens(&copy);
    assert_eq!(with_copy.token_number("app.a"), 1.0);
    assert_eq!(with_copy.token_number("app.b"), 2.0);
}

#[test]
fn the_tokens_modifier_accepts_a_set_and_a_set_can_be_put_on_several_views() {
    let mut set = TokenSet::new();
    set.length("app.pad", 5.0);
    // Views made without a display (so not built: what the views below read is not checked here);
    // the same set goes onto two of them, one through the DSL.
    let _first = Text::new("one").tokens(&set);
    let _second = elg! {
        VStack {
            Text("two")
        }
        .tokens(&set)
    };
}
