//! Test de fumée de l'UI : instancie `AppWindow` avec le backend de test de Slint
//! (aucun serveur d'affichage, aucune fenêtre réelle, aucun réseau, aucun jeu lancé).
//! Lancer : `cd native && cargo test ui_smoke`.

use crate::{AppWindow, GameData};
use slint::{ComponentHandle, ModelRc, VecModel};

const PAGES: [(i32, &str); 5] = [(0, "library"), (1, "modding"), (2, "monitor"), (3, "settings"), (4, "accounts")];

fn game(id: &str, title: &str, platform: &str, installed: bool) -> GameData {
    GameData {
        id: id.into(),
        title: title.into(),
        subtitle: "sub".into(),
        platform: platform.into(),
        genre: "RPG".into(),
        playtime: "12.5 h".into(),
        installed,
        ..Default::default()
    }
}

/// Une seule fenêtre de test par processus de test (le backend est global au thread) :
/// tout le scénario tient dans un seul `#[test]`.
#[test]
fn app_window_builds_and_every_page_renders() {
    // Le backend de test est lié au thread : on le crée dans ce thread de test.
    crate::settings::with_temp_xdg(|_| {
        i_slint_backend_testing::init_no_event_loop();
        let app = AppWindow::new().expect("AppWindow::new");
        app.window().set_size(slint::PhysicalSize::new(1280, 800));

        // Propriétés alimentées comme le fait l'application
        let games = vec![
            game("steam:1", "Half-Life", "steam", true),
            game("epic:2", "Fortnite", "epic", false),
            game("gog:3", "The Witcher 3", "gog", true),
        ];
        app.set_games(ModelRc::new(VecModel::from(games.clone())));
        app.set_recent(ModelRc::new(VecModel::from(games[..1].to_vec())));
        app.set_tag_labels(ModelRc::new(VecModel::from(vec!["All".into(), "Installed".into()])));
        app.set_installed_count(2);
        app.set_total_count(3);
        app.set_filtered_total(3);
        app.set_filter(1);
        app.set_search("half".into());

        // Aller-retour des propriétés
        use slint::Model;
        assert_eq!(app.get_games().row_count(), 3);
        assert_eq!(app.get_games().row_data(1).unwrap().title, "Fortnite");
        assert_eq!(app.get_recent().row_count(), 1);
        assert_eq!(app.get_tag_labels().row_count(), 2);
        assert_eq!(app.get_filter(), 1);
        assert_eq!(app.get_search(), "half");
        assert_eq!(app.get_installed_count(), 2);

        // Chaque page s'affiche sans panique et conserve ses propriétés
        for (idx, name) in PAGES {
            app.set_page(idx);
            app.show().unwrap_or_else(|e| panic!("show on page {name}: {e}"));
            assert_eq!(app.get_page(), idx, "page {name}");
            // Fait avancer minuteurs et animations : l'arbre est évalué pour la page courante.
            // (Le backend de test n'implémente pas `take_snapshot` et l'introspection d'éléments
            // exige SLINT_EMIT_DEBUG_INFO ; on s'en tient donc à la construction et aux propriétés.)
            slint::platform::update_timers_and_animations();
        }
        app.hide().unwrap();
    });
}
