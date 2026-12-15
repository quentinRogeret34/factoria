use std::fmt::Display;
use std::sync::atomic::{AtomicBool, Ordering};

static FRENCH: AtomicBool = AtomicBool::new(false);

pub fn set_french(on: bool) {
    FRENCH.store(on, Ordering::Relaxed);
}

pub fn is_french() -> bool {
    FRENCH.load(Ordering::Relaxed)
}

/// Translates an English UI string into the active language. Unknown strings
/// (factory names, run data) come back unchanged.
pub fn tr(s: &str) -> &str {
    translate(s, is_french())
}

/// `tr` for a template whose `{}` placeholders are filled in order.
pub fn trf(template: &str, args: &[&dyn Display]) -> String {
    let mut parts = tr(template).split("{}");
    let mut out = parts.next().unwrap_or_default().to_string();
    for (i, part) in parts.enumerate() {
        if let Some(arg) = args.get(i) {
            out.push_str(&arg.to_string());
        }
        out.push_str(part);
    }
    out
}

fn translate(s: &str, french: bool) -> &str {
    if !french {
        return s;
    }
    match s {
        // Navigation and chrome
                "Dashboard" => "Tableau de bord",
        "Projects" => "Projets",
        "Gates" => "Validations",
        "Improve" => "Amélioration",
                "All factories" => "Tous les projets",
        "all factories" => "tous les projets",
        "+  New run" => "+  Nouveau run",
        "+  New project" => "+  Nouveau projet",
        "New project" => "Nouveau projet",
        "Create project" => "Créer le projet",
        "Create a minimal Open Factory Spec project directory." => {
            "Créer un dossier projet minimal Open Factory Spec."
        }
        "Project name" => "Nom du projet",
        "Factory folder" => "Dossier du projet",
        "Target git repository" => "Dépôt git cible",
        "Repository name" => "Nom du dépôt",
        "Repository local path" => "Chemin local du dépôt",
        "Default profile" => "Profil par défaut",
        "Template to copy (optional)" => "Template à copier (facultatif)",
        "Built-in template" => "Template intégré",
        "No factory.yaml in template {}" => "Pas de factory.yaml dans le template {}",
        "Cannot copy template: {}" => "Impossible de copier le template : {}",
        "Group (optional)" => "Groupe (facultatif)",
        "Browse" => "Parcourir",
        "Sync workspaces" => "Synchroniser",
        "Sync workspace factories" => "Synchroniser les dossiers de projets",
        "Drag to resize, double-click to reset" => {
            "Glisser pour redimensionner, double-clic pour réinitialiser"
        }
        "Sync" => "Synchroniser",
        "Projects overview: runs, spend, scores and repositories" => {
            "Vue d'ensemble de vos projets : runs, dépenses, scores et dépôts"
        }
        "No project yet" => "Aucun projet",
        "Add a first project to see its runs, gates and scores here." => {
            "Ajoutez un premier projet pour voir ici ses runs, validations et scores."
        }
        "Create a new project or click Sync to discover existing factories." => {
            "Créez un nouveau projet ou cliquez sur Synchroniser pour détecter vos projets existants."
        }
        "Open" => "Ouvrir",
        "Files" => "Fichiers",
        "Archive factory" => "Archiver le projet",
        "Archived factory '{}'" => "Projet '{}' archivé",
        "Created project '{}'" => "Projet '{}' créé",
        "Synced {} factor(ies)" => "{} projet(s) synchronisé(s)",
        "Unassigned" => "Autres projets",
        "Reduce motion" => "Réduire les animations",
        "Appearance" => "Apparence",
        "Follows the system setting" => "Suit le réglage système",
        "All settings" => "Tous les réglages",
        "installed" => "installé",
        "not installed" => "non installé",
        "`{}` was not found on this machine." => "`{}` est introuvable sur ce poste.",
        "Model provider" => "Fournisseur de modèles",
        "Harness account" => "Compte du harness",
        "Custom gateway" => "Passerelle personnalisée",
        "Uses the Claude account of the config folder." => "Utilise le compte Claude du dossier de config.",
        "Any OpenRouter model through its Anthropic-compatible API." => "Tous les modèles OpenRouter via son API compatible Anthropic.",
        "Local models served by Ollama." => "Modèles locaux servis par Ollama.",
        "Any gateway that speaks the Anthropic Messages API (LiteLLM...)." => "Toute passerelle compatible avec l'API Messages d'Anthropic (LiteLLM...).",
        "Reload the model list" => "Recharger la liste des modèles",
        "Loading models..." => "Chargement des modèles...",
        "API key" => "Clé API",
        "Stored in the settings file, readable by your user only." => "Stockée dans le fichier de réglages, lisible par votre seul utilisateur.",
        "Each run launches the profile's agent CLI and `gh` with its model and folders." => "Chaque run lance le CLI d'agent du profil et `gh` avec son modèle et ses dossiers.",
        "Daemon online" => "Daemon en ligne",
        "Daemon offline" => "Daemon hors ligne",
                "+  Add factory" => "+  Importer un projet",
        "{} live run" => "{} run actif",
        "{} live runs" => "{} runs actifs",
        "Idle" => "Au repos",
        "Settings" => "Réglages",
        "Dismiss" => "Fermer",

        // Settings & model presets
        "Factory default" => "Par défaut (projet)",
        "Claude Opus (latest)" => "Claude Opus (dernier)",
        "Claude Sonnet (latest)" => "Claude Sonnet (dernier)",
        "Claude Haiku (latest)" => "Claude Haiku (dernier)",
        "Custom..." => "Personnalisé...",
        "Custom model ID" => "ID de modèle personnalisé",
        "Claude config folder" => "Dossier de config Claude",
        "Config folder" => "Dossier de config",
        "Sets `{}`. Leave empty to use {}." => "Définit `{}`. Laisser vide pour utiliser {}.",
        "GitHub CLI config folder" => "Dossier de config GitHub (gh)",
        "Optional — separate GitHub accounts per project" => {
            "Facultatif — isoler plusieurs comptes GitHub"
        }
        "API gateway URL" => "URL passerelle API (proxy / local)",
        "Optional — Ollama, LiteLLM or corporate gateway" => {
            "Facultatif — Ollama, LiteLLM ou proxy d'entreprise"
        }
        "Model override" => "Modèle utilisé",
        "Overrides the factory model for every session using this profile." => {
            "Remplace le modèle par défaut du projet pour ce profil."
        }
        "Each run launches `claude` and `gh` with the selected profile's model and folders." => {
            "Chaque session lance `claude` et `gh` avec le modèle et les dossiers du profil choisi."
        }
        "Project folders" => "Dossiers de projets",
        "Root folders scanned by Sync to auto-discover factories (e.g. ~/Developer/factories)." => {
            "Dossiers racine scannés par Synchroniser pour détecter automatiquement vos projets (ex. ~/Developer/factories)."
        }
        "+  Add folder" => "+  Ajouter un dossier",
        "Describe the task or paste a ticket URL..." => {
            "Décrivez la tâche ou collez l'URL d'un ticket..."
        }
        "Repository" => "Dépôt",
        "No folder picker found (install zenity or kdialog)." => {
            "Aucun explorateur de dossiers trouvé (installez zenity ou kdialog)."
        }

        // Modals
        "Add a factory" => "Importer un projet",
        "Path to an Open Factory Spec directory (the one holding factory.yaml)." => {
            "Chemin d'un dossier Open Factory Spec (celui qui contient factory.yaml)."
        }
        "Register" => "Enregistrer",
        "Cancel" => "Annuler",
        "New run" => "Nouveau run",
        "Start a blueprint run on one of your factories." => {
            "Lancer un run sur un plan de l'un de vos projets."
        }
        "No factory registered yet. Add one first." => {
            "Aucun projet enregistré. Importez-en un d'abord."
        }
        "Task" => "Tâche",
        "Base branch" => "Branche de base",
        "Branch" => "Branche",
        "Default" => "Défaut",
        "Close" => "Fermer",
        "Maximize" => "Agrandir",
        "Minimize" => "Réduire",
        "✔ Factory is valid" => "✔ Projet valide",
        "Problems ({})" => "Problèmes ({})",
        "line {}" => "ligne {}",
        "Drag to pan, Ctrl+scroll to zoom, drag a node to move it." => "Glisser pour se déplacer, Ctrl+molette pour zoomer, glisser une étape pour la déplacer.",
        "Reset layout" => "Réinitialiser la disposition",
        "Fit" => "Ajuster",
        "+ File" => "+ Fichier",
        "+ Folder" => "+ Dossier",
        "New file" => "Nouveau fichier",
        "New folder" => "Nouveau dossier",
        "Rename" => "Renommer",
        "Delete" => "Supprimer",
        "Delete {}?" => "Supprimer {} ?",
        "The file is removed from disk. This factory folder is not a git repository unless you made it one, so it may not be recoverable." => "Le fichier est supprimé du disque. Si le dossier du projet n'est pas un dépôt git, il ne pourra pas être récupéré.",
        "folder name" => "nom du dossier",
        "file-name.md" => "nom-du-fichier.md",
        "Invalid name: {}" => "Nom invalide : {}",
        "Cannot create or rename {}: {}" => "Impossible de créer ou renommer {} : {}",
        "Cannot delete {}: {}" => "Impossible de supprimer {} : {}",
        "Factory files" => "Fichiers",
        "Read and edit stages, workers, skills and config" => "Consulter et éditer stages, workers, skills et config",
        "Register a factory to edit its files." => "Enregistrez un projet pour éditer ses fichiers.",
        "No file open" => "Aucun fichier ouvert",
        "Pick a file on the left." => "Sélectionner un fichier à gauche.",
        "Revert" => "Annuler les modifications",
        "Edit" => "Éditer",
        "Saved. Factory reloaded." => "Enregistré. Projet rechargé.",
        "Saved, but the factory is invalid: {}" => "Enregistré, mais le projet est invalide : {}",
        "Unsaved changes: save or revert first." => "Modifications non enregistrées : enregistrer ou annuler d'abord.",
        "Cannot read {}: {}" => "Impossible de lire {} : {}",
        "Cannot write {}: {}" => "Impossible d'écrire {} : {}",
        "Migrate the City entity to Doctrine ORM..." => "Migrer l'entité City vers Doctrine ORM...",
        "Interactive terminal" => "Terminal interactif",
        "Launch run" => "Lancer le run",
        "Claude profile" => "Profil d'agent",
        "Language" => "Langue",
        "Theme" => "Thème",
        "Collapse" => "Replier",
        "Agent CLIs" => "CLI d'agents",
        "Rescan" => "Re-scanner",
        "Detected on this machine. Create a profile for an installed CLI in one click." => "Détectés sur cette machine. Créez un profil pour un CLI installé en un clic.",
        "Scanning..." => "Recherche...",
        "+  Create profile" => "+  Créer un profil",
        "{} profile(s)" => "{} profil(s)",
        "Copy" => "Copier",
        "CLI default" => "défaut du CLI",
        "Inherited ({})" => "Hérité ({})",
        "A launch profile with its own model still takes precedence." => "Un profil de lancement avec son propre modèle reste prioritaire.",
        "Cannot parse {}" => "Impossible de lire le YAML de {}",
        "Stage '{}' is not defined in {}" => "L'étape '{}' n'est pas définie dans {}",
        "Inline stages cannot be edited here; use the file editor." => "Les étapes écrites en ligne ne se modifient pas ici ; utilisez l'éditeur de fichiers.",
        "Stage model saved." => "Modèle de l'étape enregistré.",
        "Expand" => "Déplier",
        "Light" => "Clair",
        "Dark" => "Sombre",
        "Profiles" => "Profils",
        "Each run launches `claude` with the selected profile's environment." => {
            "Chaque run lance `claude` avec l'environnement du profil choisi."
        }
        "Name" => "Nom",
        "Icon" => "Icône",
        "Model" => "Modèle",
        "default" => "défaut",
        "empty = unset" => "vide = non défini",
        "+  Add profile" => "+  Ajouter un profil",
        "Remove" => "Supprimer",
        "Save" => "Enregistrer",
        "Settings saved" => "Réglages enregistrés",
        "Failed to save settings: {}" => "Échec de l'enregistrement des réglages : {}",

        // Dashboard
        "Live runs" => "Runs actifs",
        "1 gate waiting" => "1 validation en attente",
        "{} gates waiting" => "{} validations en attente",
        "Update to {}" => "Mettre à jour ({})",
        "Installing {}..." => "Installation de {}...",
        "Restart to update" => "Redémarrer pour mettre à jour",
        "Download, verify and install the new version" => "Télécharger, vérifier et installer la nouvelle version",
        "Wait for the live runs to finish: restarting stops them" => "Attendez la fin des runs en cours : redémarrer les arrête",
        "Quit and reopen Factoria on the new version" => "Quitter et rouvrir Factoria sur la nouvelle version",
        "Update failed: {}" => "Échec de la mise à jour : {}",
        "Restart failed: {}" => "Échec du redémarrage : {}",
        "Gate waiting for you" => "Une validation vous attend",
        "Run finished" => "Run terminé",
        "Run failed" => "Run en échec",
        "Open Factoria" => "Ouvrir Factoria",
        "Quit Factoria" => "Quitter Factoria",
        "Latest runs" => "Derniers runs",
        "Switch project" => "Changer de projet",
        "View all" => "Tout voir",
        "Average score · {}" => "Score moyen · {}",
        "{} pts  last 5 runs vs before" => "{} pts  5 derniers runs vs avant",
        "{} scored run(s)" => "{} run(s) noté(s)",
        "Pending gates" => "Validations en attente",
        "Spend" => "Dépense",
        "No runs yet" => "Aucun run",
        "Register a factory, then launch a run to see it here." => {
            "Enregistrez un projet puis lancez un run pour le voir ici."
        }
        "Stage" => "Étape",
        "not started" => "non démarré",
        "no scores yet" => "pas encore de score",
        "Recent runs" => "Runs récents",
        "Status" => "Statut",
        "Cost" => "Coût",
        "Started" => "Démarré",
        "No run matches this filter." => "Aucun run ne correspond à ce filtre.",
        "All" => "Tous",
        "Working" => "En cours",
        "Blocked" => "Bloqué",
        "Done" => "Terminé",
        "Failed" => "Échoué",
        "Nothing is waiting on you." => "Rien ne vous attend.",
        "✔ Approve" => "✔ Approuver",
        "Review" => "Examiner",
        "Score trend over runs" => "Tendance des scores par run",
        "No factory registered." => "Aucun projet enregistré.",

        // Run and gate statuses (database values shown as-is in English)
        "working" | "running" => "en cours",
        "blocked" => "bloqué",
        "done" => "terminé",
        "failed" => "échoué",
        "idle" => "à votre tour",
        "approved" => "approuvé",
        "revise" => "à reprendre",
        "pending" => "en attente",
        "killed" => "tué",
        "resolved" => "résolu",
        "active" => "actif",
        "gate" => "validation",

        // Sessions
        "Interactive Claude Code terminals" => "Terminaux interactifs",
        "No active session" => "Aucune session active",
        "Launch an interactive run to drive Claude Code from here." => {
            "Lancez un run interactif pour piloter l'agent d'ici."
        }
        "+  New interactive run" => "+  Nouveau run interactif",
        "Kill" => "Tuer",
        "Review gate" => "Examiner la validation",
        "Killed session {}" => "Session {} tuée",
        "Ctrl+Shift+Tab leaves the terminal" => "Ctrl+Maj+Tab pour quitter le terminal",
        "Scroll +{} (jump ↓)" => "Défilement +{} (aller ↓)",
        "Process exited with code {}" => "Processus terminé avec le code {}",
        "Process exited" => "Processus terminé",

        // Blueprint
        "How work flows through the factory" => "Comment le travail traverse le projet",
        "No factory" => "Aucun projet",
        "Register a factory to see its blueprint." => {
            "Enregistrez un projet pour voir ses plans."
        }
        "Factory not loaded" => "Projet non chargé",
        "Could not load '{}'." => "Impossible de charger '{}'.",
        "No blueprint" => "Aucun plan",
        "'{}' does not define a blueprint." => "'{}' ne définit pas de plan.",
        "start" => "début",
        "end" => "fin",
        "(no prompt)" => "(pas de prompt)",
        "Inputs" => "Entrées",
        "Outputs" => "Sorties",

        // Gates
        "Human checkpoints waiting for a decision" => {
            "Points de contrôle humains en attente de décision"
        }
        "All clear" => "Rien à signaler",
        "No gate is waiting on you." => "Aucune validation ne vous attend.",
        "Feedback for the agent (required to revise)" => {
            "Retour pour l'agent (obligatoire pour reprendre)"
        }
        "✔  Approve" => "✔  Approuver",
        "↺  Revise" => "↺  Reprendre",
        "History" => "Historique",

        // Scores
        "Scorer results for a run" => "Résultats des scorers pour un run",
        "Scoring{}" => "Notation{}",
        "↻  Re-score" => "↻  Re-noter",
        "No run selected" => "Aucun run sélectionné",
        "Pick a run to inspect its scores." => "Choisissez un run pour voir ses scores.",
        "Aggregate" => "Agrégat",
        "Score history · {}" => "Historique des scores · {}",
        "no scored runs yet" => "aucun run noté",
        "No scores yet" => "Aucun score",
        "Re-score the run to evaluate it." => "Re-notez le run pour l'évaluer.",
        "Select a run" => "Choisir un run",

        // Benchmarks
        "Replay real tasks to compare factory versions" => {
            "Rejouer des tâches réelles pour comparer des versions du projet"
        }
        "Run a suite" => "Lancer une suite",
        "(none)" => "(aucune)",
        "Ref B (optional)" => "Ref B (facultatif)",
        "Running{}" => "En cours{}",
        "▶  Run suite" => "▶  Lancer la suite",
        "No benchmark results" => "Aucun résultat de benchmark",
        "Run a suite to compare two factory refs." => {
            "Lancez une suite pour comparer deux refs du projet."
        }
        "Comparison" => "Comparaison",
        "Cost A" => "Coût A",
        "Cost B" => "Coût B",
        "Δ cost" => "Δ coût",
        "Benchmark {}/{}" => "Benchmark {}/{}",
        "Register a project to manage and run benchmarks." => {
            "Enregistrez un projet pour gérer et lancer des benchmarks."
        }
        "Create a new benchmark suite" => "Créer une nouvelle suite de benchmark",
        "Project suites ({})" => "Suites du projet ({})",
        "No benchmark suite yet" => "Aucune suite de benchmark",
        "Create a suite or promote a finished run from Sessions." => {
            "Créez une suite ou ajoutez un run terminé depuis Sessions."
        }
        "Create suite" => "Créer une suite",
        "{} task(s)" => "{} tâche(s)",
        "Evaluated" => "Évaluée",
        "Never run" => "Jamais lancée",
        "Suite tasks ({})" => "Tâches de la suite ({})",
        "No task in this suite yet. Click + Task or promote a run from Sessions." => {
            "Aucune tâche dans cette suite. Cliquez sur + Tâche ou ajoutez un run depuis Sessions."
        }
        "Tip: promote any finished run from Sessions as a benchmark task here." => {
            "Astuce : ajoutez n'importe quel run terminé depuis Sessions comme tâche ici."
        }
        "Applied scorers" => "Scorers appliqués",
        "No benchmark suite selected" => "Aucune suite sélectionnée",
        "Create a suite on the left or promote a finished run from Sessions to start comparing factory versions and models." => {
            "Créez une suite à gauche ou ajoutez un run terminé depuis Sessions pour comparer des versions de factory et des modèles."
        }
        "Running · {}/{} runs" => "En cours · {}/{} runs",
        "Last run {}" => "Dernier run {}",
        "Stopping..." => "Arrêt...",
        "Stop" => "Arrêter",
        "Run comparison" => "Lancer la comparaison",
        "Run evaluation" => "Lancer l'évaluation",
        "Add at least one task to run this suite." => {
            "Ajoutez au moins une tâche pour lancer cette suite."
        }
        "Select recorded A and B runs" => "Choisir les campagnes A et B enregistrées",
        "Benchmark run {} is ephemeral (worktree cleaned up after scoring)" => {
            "Le run de benchmark {} est éphémère (worktree nettoyé après notation)"
        }
        "A · REFERENCE" => "A · RÉFÉRENCE",
        "B · CANDIDATE" => "B · CANDIDAT",
        "Locked while running" => "Verrouillé pendant le run",
        "Baseline" => "Référence",
        "Evaluate A only" => "Évaluer A seul",
        "Factory version" => "Version factory",
        "Model / profile" => "Modèle / profil",
        "Factory default ({})" => "Défaut factory ({})",
        "Config · {}" => "Config · {}",
        "Evaluates {} ({}) alone · {} task(s) = {} headless run(s)" => {
            "Évalue {} ({}) seul · {} tâche(s) = {} run(s) headless"
        }
        "Compares 2 factory versions ({} vs {}) with the same model · {} task(s) × 2 = {} headless runs" => {
            "Compare 2 versions de la factory ({} vs {}) avec le même modèle · {} tâche(s) × 2 = {} runs headless"
        }
        "Compares 2 models ({} vs {}) on the same factory ({}) · {} task(s) × 2 = {} headless runs" => {
            "Compare 2 modèles ({} vs {}) sur la même factory ({}) · {} tâche(s) × 2 = {} runs headless"
        }
        "Compares factory version and model ({} / {} vs {} / {}) · {} headless runs" => {
            "Compare version de factory et modèle ({} / {} vs {} / {}) · {} runs headless"
        }
        "A and B are identical ({}) — pick a different factory ref or model to compare" => {
            "A et B sont identiques ({}) — choisissez une autre version ou un autre modèle pour comparer"
        }
        "+ Compare with B" => "+ Comparer avec B",
        "Refresh git branches" => "Rafraîchir les branches git",
        "Preparing worktree..." => "Préparation du worktree...",
        "Task {}/{} · {}" => "Tâche {}/{} · {}",
        "isolated worktree" => "worktree isolé",
        "{} done · 1 running · {} queued" => "{} terminés · 1 en cours · {} en attente",
        "Progress by task" => "Avancement par tâche",
        "A · running" => "A · en cours",
        "B · running" => "B · en cours",
        "running..." => "en cours...",
        "No benchmark results yet" => "Aucun résultat de benchmark",
        "Add a task to this suite (or promote a finished run from Sessions) before running a comparison." => {
            "Ajoutez une tâche à cette suite (ou ajoutez un run terminé depuis Sessions) avant de lancer une comparaison."
        }
        "Suite '{}' has {} task(s) ready. Pick A and B above and launch the comparison." => {
            "La suite '{}' a {} tâche(s) prête(s). Choisissez A et B ci-dessus et lancez la comparaison."
        }
        "Verdict" => "Verdict",
        "Average score" => "Score moyen",
        "Total cost" => "Coût total",
        "Pass rate" => "Réussite",
        "{} regression(s)" => "{} régression(s)",
        "Improved · 0 regression" => "Amélioration · 0 régression",
        "Degraded" => "Dégradation",
        "No significant change" => "Aucun écart significatif",
        "Single-ref baseline" => "Évaluation seule (A)",
        "{} task(s) scored" => "{} tâche(s) notée(s)",
        "Total cost (A)" => "Coût total (A)",
        "A {}/{} · B {}/{} · {} failed" => "A {}/{} · B {}/{} · {} échec",
        "{} failed" => "{} échec",
        "Results by task" => "Résultats par tâche",
        "done · {} scorer(s)" => "terminé · {} scorer(s)",
        "not run" => "non exécutée",
        "No scorer breakdown recorded for this task." => {
            "Aucun détail de scorer enregistré pour cette tâche."
        }
        "SCORER" => "SCORER",
        "RATIONALE (CANDIDATE B)" => "JUSTIFICATION (CANDIDAT B)",
        "RATIONALE" => "JUSTIFICATION",
        "Edit task" => "Modifier la tâche",
        "View run A" => "Voir run A",
        "View run B" => "Voir run B",
        "New benchmark suite" => "Nouvelle suite de benchmark",
        "Creates benchmarks/<slug>/suite.yaml in the active project." => {
            "Crée benchmarks/<slug>/suite.yaml dans le projet actif."
        }
        "Display name" => "Nom affiché",
        "Slug (folder name)" => "Identifiant (dossier)",
        "Description (optional)" => "Description (facultatif)",
        "Created benchmark suite '{}'" => "Suite de benchmark '{}' créée",
        "Add this run as a benchmark task" => "Ajouter ce run comme tâche de benchmark",
        "Edit benchmark task" => "Modifier la tâche de benchmark",
        "New benchmark task" => "Nouvelle tâche de benchmark",
        "Saves a reproducible task with its prompt, base commit and success criteria." => {
            "Enregistre une tâche reproductible avec son prompt, son commit de départ et ses critères de succès."
        }
        "Benchmark suite" => "Suite de benchmark",
        "Existing" => "Existante",
        "Task ID (slug)" => "Identifiant (slug)",
        "Starting commit (startingRepoRefs)" => "Commit de départ (startingRepoRefs)",
        "Captured from run" => "Repris automatiquement du run",
        "Task prompt" => "Prompt de la tâche",
        "Describe the coding task to replay..." => "Décrivez la tâche de code à rejouer...",
        "Success criteria (successCriteria)" => "Critères de succès (successCriteria)",
        "What scorers check to grade whether the task succeeded..." => {
            "Ce que les scorers vérifient pour noter la réussite de la tâche..."
        }
        "Save task" => "Enregistrer la tâche",
        "Saved benchmark task '{}' in suite '{}'" => {
            "Tâche de benchmark '{}' enregistrée dans la suite '{}'"
        }
        "Task slug cannot be empty" => "L'identifiant de la tâche est vide",
        "Stopping benchmark after current task..." => {
            "Arrêt du benchmark après la tâche en cours..."
        }
        "score {:.0}%" => "score {:.0}%",
        "All tests and linters pass without regressions and the requested behavior is implemented cleanly." => {
            "Les tests et linters passent sans régression et le comportement demandé est implémenté proprement."
        }

        // Improve
        "Proposals learned from low-scoring runs" => {
            "Propositions tirées des runs les moins bien notés"
        }
        "Analyzing{}" => "Analyse{}",
        "Run improve" => "Lancer l'amélioration",
        "benchmark suite" => "suite de benchmark",
        "Proposals only touch skills/, workers/ and stages/ on an improve/<date> branch. Nothing is merged for you." => {
            "Les propositions ne touchent que skills/, workers/ et stages/ sur une branche improve/<date>. Rien n'est fusionné à votre place."
        }
        "No proposal yet" => "Aucune proposition",
        "Run improve to analyze the lowest-scoring runs." => {
            "Lancez l'amélioration pour analyser les runs les moins bien notés."
        }
        "from {} · {}" => "depuis {} · {}",
        "Cost Δ" => "Coût Δ",
        "Changed files" => "Fichiers modifiés",
        "No file changes recorded." => "Aucune modification de fichier enregistrée.",
        "Benchmark deltas" => "Écarts de benchmark",
        "New" => "Nouveau",
        "(no diff available)" => "(aucun diff disponible)",

        // GitHub
        "Pull requests and branch health" => "Pull requests et état des branches",
        "Refresh" => "Rafraîchir",
        "Loading{}" => "Chargement{}",
        "Branches" => "Branches",
        "Open pull requests" => "Pull requests ouvertes",
        "No open pull request." => "Aucune pull request ouverte.",
        "draft" => "brouillon",
        "No workflow run" => "Aucune exécution de workflow",
        "Branch not found" => "Branche introuvable",
        "GitHub unavailable" => "GitHub indisponible",
        "Track more branches (main, staging...) with x-github.branches in factory.yaml." => {
            "Suivez d'autres branches (main, staging...) avec x-github.branches dans factory.yaml."
        }
        "passing" => "OK",
        "failing" => "en échec",
        "success" => "succès",
        "failure" => "échec",
        "cancelled" => "annulé",
        "in_progress" => "en cours",
        "queued" => "en file",
        "APPROVED" => "approuvée",
        "CHANGES_REQUESTED" => "modifs demandées",
        "REVIEW_REQUIRED" => "revue requise",
        "updated {}" => "mise à jour {}",
        "Register a project to manage Git branches, issues and pull/merge requests." => {
            "Enregistrez un projet pour gérer vos branches Git, issues et PR/MR."
        }
        "Repository unavailable" => "Dépôt indisponible",
        "Configure GitHub or GitLab connection" => "Configurer la connexion GitHub ou GitLab",
        "Forge connection" => "Connexion Forge",
        "(no origin)" => "(aucun remote origin)",
        "API Token" => "Token API",
        "Not connected" => "Non connecté",
        "Configure" => "Configurer",
        "Tracked branches ({})" => "Branches suivies ({})",
        "Track" => "Suivre",
        "Branch name to track" => "Nom de branche à suivre",
        "Local & worktrees ({})" => "Locales & worktrees ({})",
        "No local feature branch." => "Aucune branche locale.",
        "local · unpushed" => "locale · non poussée",
        "pushed" => "poussée",
        "Open on GitLab" => "Ouvrir sur GitLab",
        "Open on GitHub" => "Ouvrir sur GitHub",
        "Issues ({})" => "Issues ({})",
        "Issues" => "Issues",
        "Merge requests ({})" => "Merge requests ({})",
        "Merge requests" => "Merge requests",
        "Pull requests ({})" => "Pull requests ({})",
        "Pull requests" => "Pull requests",
        "Pipelines ({})" => "Pipelines ({})",
        "Pipelines" => "Pipelines",
        "Branches ({})" => "Branches ({})",
        "Configure GitLab" => "Configurer GitLab",
        "Configure GitHub" => "Configurer GitHub",
        "New issue" => "Nouvelle issue",
        "New MR" => "Nouvelle MR",
        "New PR" => "Nouvelle PR",
        "{} ({}) not connected" => "{} ({}) non connecté",
        "Add a Personal Access Token (or authenticate the CLI) to load issues, MRs/PRs and pipelines. Local Git remains available." => {
            "Ajoutez un Personal Access Token (ou authentifiez le CLI) pour voir les issues, MR/PR et pipelines. La vue Git locale reste active."
        }
        "Connect your forge to browse and create issues" => {
            "Connectez votre forge pour consulter et créer des issues"
        }
        "Launching a run from an issue pre-fills the prompt, branch and auto-creates a PR/MR with Closes #id." => {
            "Lancer un run depuis une issue pré-remplit le prompt, la branche et active la création auto de la MR/PR avec Closes #id."
        }
        "Open issues" => "Issues ouvertes",
        "No open issue." => "Aucune issue ouverte.",
        "Open in browser" => "Ouvrir dans le navigateur",
        "Run + {}" => "Lancer run + {}",
        "{} open" => "{} ouvertes",
        "{} ready · {} draft" => "{} prêtes · {} brouillon",
        "{} ready · {} draft · {} merged" => "{} prêtes · {} brouillon · {} fusionnées",
        "{} local · {} remote" => "{} locales · {} distantes",
        "conflicts" => "conflits",
        "· {} comment(s)" => "· {} commentaire(s)",
        "Recent merged merge requests" => "Merge requests fusionnées récemment",
        "Recent merged pull requests" => "Pull requests fusionnées récemment",
        "{} recent" => "{} récentes",
        "merged" => "fusionnée",
        "Connect your forge to view CI pipelines and recent commits" => {
            "Connectez votre forge pour voir les pipelines CI et commits récents"
        }
        "Recent pipelines" => "Pipelines récents",
        "Workflow runs" => "Exécutions CI",
        "{} runs" => "{} exécutions",
        "{} passing · {} failing" => "{} vert · {} échec",
        "Default branch CI" => "CI branche par défaut",
        "In progress / cancelled" => "En cours / annulés",
        "{} cancelled" => "{} annulés",
        "{} recent commit(s)" => "{} commit(s) récent(s)",
        "Recent CI pipelines" => "Pipelines CI récents",
        "Recent workflow runs" => "Workflows CI récents",
        "No CI pipeline found." => "Aucun pipeline CI trouvé.",
        "Recent commits" => "Commits récents",
        "Remote branches ({})" => "Branches distantes ({})",
        "protected" => "protégée",
        "remote only" => "distante uniquement",
        "Leave blank to use default glab config" => {
            "Laisser vide pour utiliser la config glab par défaut"
        }
        "Leave blank to use default gh config" => {
            "Laisser vide pour utiliser la config gh par défaut"
        }
        "Primary target repository" => "Dépôt cible principal",
        "Workspace repositories" => "Dépôts montés dans le workspace",
        "{} writable · {} read-only" => "{} modifiable(s) · {} lecture seule",
        "Target" => "Cible",
        "Dependency" => "Dépendance",
        "Transitive" => "Transitive",
        "Sibling" => "Autre",
        "Writable" => "Modifiable",
        "Read-only" => "Lecture seule",
        "Excluded" => "Exclu",
        "Chained MR order:" => "Ordre MR chaînées :",
        "Add a repository" => "Ajouter un dépôt",
        "Project repositories ({})" => "Dépôts du projet ({})",
        "All repositories" => "Tous les dépôts",
        "Root" => "Racine",
        "Nested" => "Imbriqué",
        "Submodule" => "Submodule",
        "Scan a folder →" => "Scanner un dossier →",
        "Scan folder for multi-repo →" => "Scanner un dossier multi-dépôts →",
        "Repositories & dependencies · {}" => "Dépôts & dépendances · {}",
        "{} repo(s) · valid graph" => "{} dépôt(s) · graphe valide",
        "Add repository" => "Ajouter un dépôt",
        "Scan a folder" => "Scanner un dossier",
        "Merge order:" => "Ordre de fusion :",
        "MR #{}" => "MR #{}",
        "MR order #{}" => "MR ordre #{}",
        "Standalone repositories" => "Dépôts indépendants",
        "depends on" => "dépend de",
        "Writable by default" => "Modifiable par défaut",
        "Read-only by default" => "Lecture seule par défaut",
        "Root (no dependency)" => "Racine (aucune dépendance)",
        "(unmapped)" => "(non mappé)",
        "Read-only repositories are mounted as clean detached worktrees during multi-repo runs and are never modified or pushed." => {
            "Les dépôts en lecture seule sont montés en worktree détaché propre lors des runs multi-dépôts et ne sont jamais modifiés ni poussés."
        }
        "Discover repositories · {}" => "Découvrir des dépôts · {}",
        "{} repo(s) · {} inferred link(s) ({} ms)" => "{} dépôt(s) · {} lien(s) auto-détecté(s) ({} ms)",
        "Browse…" => "Parcourir…",
        "All ({})" => "Tous ({})",
        "Selected ({})" => "Sélectionnés ({})",
        "Submodules ({})" => "Submodules ({})",
        "Auto-detect dependencies" => "Auto-détecter les dépendances",
        "No git repository found in this directory." => "Aucun dépôt git trouvé dans ce dossier.",
        "{} selected · updates factory.yaml & targets.local.yaml" => {
            "{} sélectionné(s) · met à jour factory.yaml & targets.local.yaml"
        }
        "Import {} repo(s)" => "Importer {} dépôt(s)",
        "Select root folder to scan" => "Choisir le dossier racine à scanner",
        "Select at least one repository to import" => "Sélectionnez au moins un dépôt à importer",
        "Imported {} repository(ies)" => "{} dépôt(s) importé(s)",
        "Edit repository · {}" => "Modifier le dépôt · {}",
        "Add repository · {}" => "Ajouter un dépôt · {}",
        "Local git folder" => "Dossier git local",
        "Owner / group" => "Organisation / groupe",
        "Default branch" => "Branche par défaut",
        "Forge (optional)" => "Forge (optionnel)",
        "Default run access" => "Accès par défaut en run",
        "Depends on" => "Dépend de",
        "Select git repository folder" => "Choisir le dossier du dépôt git",
        "Repository name cannot be empty" => "Le nom du dépôt ne peut pas être vide",
        "Saved repository '{}'" => "Dépôt « {} » enregistré",
        "Removed repository '{}'" => "Dépôt « {} » retiré",
        "MR / PR ({})" => "MR / PR ({})",
        "Loading..." => "Chargement...",
        "MR / PR (all repos)" => "MR / PR (tous dépôts)",
        "{} multi-repo chain(s)" => "{} chaîne(s) multi-dépôts",
        "{} recent runs" => "{} exécutions récentes",
        "Multi-repo workspace" => "Workspace multi-git",
        "{} repo(s)" => "{} dépôt(s)",
        "{} remote branches" => "{} branches distantes",
        "Chained MRs · {}" => "Chaîne de MR · {}",
        "Merge in dependency order (#1 → #N)" => "Fusionner dans l'ordre des dépendances (#1 → #N)",
        "Open MR / PR across all repositories ({})" => "MR / PR ouvertes sur tous les dépôts ({})",
        "No open merge or pull request." => "Aucune merge ou pull request ouverte.",
        "Open issues (all repos)" => "Issues ouvertes (tous dépôts)",
        "Run + MR" => "Lancer run + MR",
        "Recent CI pipelines (all repos)" => "Pipelines CI récents (tous dépôts)",
        "Remote branches (all repos)" => "Branches distantes (tous dépôts)",
        "unchanged · skipped" => "inchangé · ignoré",
        "{} file(s) · +{} -{}" => "{} fichier(s) · +{} -{}",
        "no diff" => "aucun diff",
        "Pushing..." => "Push en cours...",
        "Push all & create chained MRs ({})" => "Tout pousser & créer MR chaînées ({})",
        "Clean up workspace" => "Nettoyer le workspace",
        "Open MR/PR" => "Ouvrir MR/PR",
        "Changed files ({})" => "Fichiers modifiés ({})",
        "No file modified." => "Aucun fichier modifié.",
        "Auto-generated MR body" => "Corps MR auto-généré",
        "Unified diff" => "Diff unifié",
        "No diff to display." => "Aucun diff à afficher.",
        "Removed multi-repo workspace" => "Workspace multi-dépôts nettoyé",
        "No modified writable repository to push." => "Aucun dépôt modifiable avec changements à pousser.",
        "Failed to create multi-repo workspace: {}" => "Impossible de créer le workspace multi-dépôts : {}",
        "CI Pipelines" => "Pipelines CI",
        "CI Checks" => "Checks CI",
        "{} failing" => "{} échec",
        "{} running" => "{} en cours",
        "{} passing" => "{} vert",
        "{} passing · {} pending · {} failing" => "{} vert · {} en cours · {} échec",
        "Local Git & worktrees" => "Git local & worktrees",
        "{} branch(es)" => "{} branche(s)",
        "{} worktree(s) · {} unpushed" => "{} worktree(s) · {} non poussée(s)",
        "CI failing" => "CI en échec",
        "Fix with run" => "Corriger via un run",
        "View run" => "Voir le run",
        "Connect your forge to view pull/merge requests and CI status" => {
            "Connectez votre forge pour voir les PR/MR et l'état de la CI"
        }
        "Push & create MR" => "Pousser & créer MR",
        "Push & create PR" => "Pousser & créer PR",
        "{} local branch(es) ready to push" => "{} branche(s) locale(s) prête(s) à pousser",
        "Push" => "Pousser",
        "Active branch:" => "Branche active :",
        "modified" => "modifiée",
        "clean" => "propre",
        "Create MR" => "Créer MR",
        "Create PR" => "Créer PR",
        "Local branches & Factoria worktrees" => "Branches locales & Worktrees Factoria",
        "{} branch(es) · {} worktree(s)" => "{} branche(s) · {} worktree(s)",
        "Only the default branch exists locally. Launch a run to create a feature branch." => {
            "Seule la branche par défaut existe localement. Lancez un run pour créer une branche."
        }
        "↑{} unpushed" => "↑{} non poussés",
        "local only" => "locale uniquement",
        "synced" => "synchronisée",
        "Clean up" => "Nettoyer",
        "Remove this Factoria worktree" => "Supprimer ce worktree Factoria",
        "Forge connection · {}" => "Connexion Forge · {}",
        "Independent of AI agent profiles — bound to the repository's git host." => {
            "Indépendante des profils d'agents IA · associée à l'hôte git du dépôt."
        }
        "Forge type" => "Type de forge",
        "Host (domain)" => "Hôte (domaine)",
        "Authentication method" => "Méthode d'authentification",
        "Local CLI (gh)" => "CLI local (gh)",
        "Local CLI (glab)" => "CLI local (glab)",
        "Direct API Token (recommended)" => "Token API direct (recommandé)",
        "Personal Access Token" => "Personal Access Token",
        "scope: api · saved locally (0600)" => "scope : api · stocké localement (0600)",
        "scope: repo · saved locally (0600)" => "scope : repo · stocké localement (0600)",
        "Hide" => "Masquer",
        "Show" => "Afficher",
        "CLI config folder (optional)" => "Dossier config CLI (facultatif)",
        "Testing..." => "Test en cours...",
        "Test connection" => "Tester la connexion",
        "Host cannot be empty" => "L'hôte ne peut pas être vide",
        "Saved forge connection for {}" => "Connexion Forge enregistrée pour {}",
        "Create a Merge Request" => "Créer une Merge Request",
        "Create a Pull Request" => "Créer une Pull Request",
        "Source branch" => "Branche source",
        "Target branch" => "Branche cible",
        "Title" => "Titre",
        "Description" => "Description",
        "Summary of changes (e.g. Closes #128)..." => "Résumé des changements (ex. Closes #128)...",
        "Push source branch to origin before creating" => {
            "Pousser la branche source sur origin avant création"
        }
        "Draft" => "Brouillon",
        "Creating..." => "Création...",
        "Created PR/MR: {}" => "PR/MR créée : {}",
        "Could not create PR/MR: {}" => "Impossible de créer la PR/MR : {}",
        "Short description of the issue" => "Description courte de l'issue",
        "Context, steps to reproduce or acceptance criteria..." => {
            "Contexte, étapes pour reproduire ou critères d'acceptation..."
        }
        "Labels (comma-separated)" => "Labels (séparés par des virgules)",
        "Launch a run with PR/MR right after creation" => {
            "Lancer un run avec MR/PR juste après création"
        }
        "Opens New run pre-filled with the issue, branch and auto-PR/MR (Closes #id)." => {
            "Ouvre « Nouveau run » pré-rempli avec l'issue, la branche et la fin de run auto (commit + push + MR/PR avec Closes #id)."
        }
        "Create & launch run" => "Créer & lancer le run",
        "Create issue" => "Créer l'issue",
        "Created issue #{}: {}" => "Issue #{} créée : {}",
        "Created issue: {}" => "Issue créée : {}",
        "Could not create issue: {}" => "Impossible de créer l'issue : {}",
        "Now tracking branch '{}'" => "Branche '{}' désormais suivie",

        // Relative time
        "just now" => "à l'instant",
        "{}m ago" => "il y a {} min",
        "{}h ago" => "il y a {} h",
        "{}d ago" => "il y a {} j",
        "{} in / {} out" => "{} entrée / {} sortie",

        // Status messages
        "Re-scored run {} ({} scorer(s))" => "Run {} re-noté ({} scorer(s))",
        "Re-score failed: {}" => "Échec de la re-notation : {}",
        "Benchmark failed: {}" => "Échec du benchmark : {}",
        "Improve failed: {}" => "Échec de l'amélioration : {}",
        "Headless run {} finished: {}" => "Run headless {} terminé : {}",
        "Headless run {} failed: {}" => "Échec du run headless {} : {}",
        "Failed to resolve gate {}: {}" => "Impossible de résoudre la validation {} : {}",
        "Factory path cannot be empty" => "Le chemin du projet est vide",
        "Invalid factory: {}" => "Projet invalide : {}",
        "Registered factory '{}'" => "Projet '{}' enregistré",
        "Task prompt cannot be empty" => "La tâche ne peut pas être vide",
        "Unknown factory '{}'" => "Projet inconnu '{}'",
        "Failed to load factory: {}" => "Échec du chargement du projet : {}",
        "Failed to create worktree: {}" => "Échec de création du worktree : {}",
        "Failed to generate run config: {}" => "Échec de génération de la config du run : {}",
        "Started interactive PTY run {} ({})" => "Run interactif {} lancé ({})",
        "Failed to spawn PTY terminal: {}" => "Échec du lancement du terminal : {}",
        "Started headless run {} in background ({})" => {
            "Run headless {} lancé en arrière-plan ({})"
        }
        "Gate {} marked '{}'" => "Validation {} marquée '{}'",
        "Gate {} marked '{}' (offline DB)" => "Validation {} marquée '{}' (base hors ligne)",
        "Run not found" => "Run introuvable",
        "Factory not found for run" => "Projet introuvable pour ce run",
        "Run has no worktree on disk to score" => "Le run n'a pas de worktree à noter",
        "Benchmark suite name cannot be empty" => "Le nom de la suite de benchmark est vide",
        "Benchmark '{}' completed for {} ({} task(s))" => {
            "Benchmark '{}' terminé pour {} ({} tâche(s))"
        }
        " and {}" => " et {}",
        "Created improvement proposal branch '{}'" => {
            "Branche de proposition d'amélioration '{}' créée"
        }
        // Plans, run hub and navigation
        "Factories" => "Projets",
        "Factory" => "Projet",
        "Execution" => "Exécution",
        "Design" => "Conception",
        "Quality" => "Qualité",
        "Plans" => "Plans",
        "Manage" => "Gérer",
        "Click again to show all projects" => "Cliquer à nouveau pour afficher tous les projets",
        "1 plan" => "1 plan",
        "{} plans" => "{} plans",
        "1 active" => "1 actif",
        "{} active" => "{} actifs",
        "Go to a project, plan, run or stage..." => "Aller à un projet, plan, run ou étape...",
        "Command palette" => "Palette de commandes",
        "Type a command or search..." => "Tapez une commande ou recherchez...",
        "Esc" => "Échap",
        "Recent" => "Récents",
        "Actions" => "Actions",
        "Go to" => "Aller à",
        "Add factory" => "Importer un projet",
        "Open gates" => "Ouvrir les validations",
        "{} pending" => "{} en attente",
        "Open plans" => "Ouvrir les plans",
        "Open benchmarks" => "Ouvrir les benchmarks",
        "Switch to dark theme" => "Passer en thème sombre",
        "Switch to light theme" => "Passer en thème clair",
        "Navigate" => "Naviguer",
        "Run command" => "Exécuter",
        "No match." => "Aucun résultat.",
        "Project" => "Projet",
        "Plan" => "Plan",
        "No project" => "Aucun projet",
        "Register a project to see its plans." => "Enregistrez un projet pour voir ses plans.",
        "Project not loaded" => "Projet non chargé",
        "No plan" => "Aucun plan",
        "'{}' does not define a plan." => "'{}' ne définit pas de plan.",
        "main" => "principal",
        "inherited" => "hérité",
        "Add a plan (x-blueprints in factory.yaml)" => "Ajouter un plan (x-blueprints dans factory.yaml)",
        "Add a plan" => "Ajouter un plan",
        "Project plans ({})" => "Plans du projet ({})",
        "Project workers" => "Workers du projet",
        "{} defined" => "{} définis",
        "1 stage" => "1 étape",
        "{} stages" => "{} étapes",
        "1 gate" => "1 gate",
        "{} gates" => "{} gates",
        "Launch" => "Lancer",
        "Follow a run" => "Suivre un run",
        "Structure" => "Structure",
        "No run on this plan yet." => "Aucun run sur ce plan pour l'instant.",
        "waiting" => "attente",
        "finished" => "terminé",
        "Reset" => "Réinit.",
        "Pending" => "En attente",
        "Quick run access" => "Accès rapide au run",
        "Open the terminal session" => "Voir la session terminal",
        "Inspect the branch on GitHub" => "Inspecter la branche sur GitHub",
        "Possible next steps" => "Suites possibles",
        "{} lines" => "{} lignes",
        "Gate" => "Validation (gate)",
        "No gate on this stage." => "Aucune gate sur cette étape.",
        "Always" => "Toujours",
        "Inputs / outputs" => "Entrées / sorties",
        "Input" => "Entrée",
        "Output" => "Sortie",
        "Note or revision request (optional)..." => "Note ou demande de révision (facultatif)...",
        "Approve" => "Approuver",
        "Revise" => "Réviser",
        "Stage execution" => "Exécution de l'étape",
        "Tokens / cost" => "Tokens / coût",
        "Pick a run on the dashboard." => "Choisissez un run dans le tableau de bord.",
        "Graph" => "Graphe",
        "worktree active" => "worktree actif",
        "no worktree" => "pas de worktree",
        "Back to dashboard" => "Retour tableau de bord",
        "No terminal for this run" => "Pas de terminal pour ce run",
        "Headless runs and runs from a previous session have no live terminal. Follow the graph instead." => "Les runs headless et ceux d'une session précédente n'ont pas de terminal actif. Suivez plutôt le graphe.",
        "average {}%" => "moyenne {}%",
        "Plans:" => "Plans :",
        "No scored run yet: score a run first." => "Aucun run noté : notez d'abord un run.",
        "No benchmark suite" => "Aucune suite de benchmark",
        "Average per scorer" => "Moyenne par scorer",
        "Latest scored runs" => "Derniers runs notés",
        "Register a project to edit its files." => "Enregistrez un projet pour éditer ses fichiers.",
        "Agent profile" => "Profil d'agent",
        "Collapse sidebar" => "Replier le menu",
        "Expand sidebar" => "Déplier le menu",
        "Collapse sidebar ({})" => "Replier le menu ({})",
        "Expand sidebar ({})" => "Déplier le menu ({})",
        "Manage projects" => "Gérer les projets",
        "Active ({})" => "Actives ({})",
        "History ({})" => "Historique ({})",
        "Select all" => "Tout sélectionner",
        "Delete selected ({})" => "Supprimer la sélection ({})",
        "No past run" => "Aucun run passé",
        "Finished runs of this project show up here." => "Les runs terminés de ce projet apparaissent ici.",
        "Resume" => "Reprendre",
        "Delete {} run(s)?" => "Supprimer {} run(s) ?",
        "Their stages, gates and scores are removed from history. Branches are kept." => "Leurs étapes, validations et scores sont retirés de l'historique. Les branches sont conservées.",
        "Also remove their worktrees" => "Supprimer aussi leurs worktrees",
        "Deleted {} run(s)" => "{} run(s) supprimé(s)",
        "Deleted {} run(s); worktree: {}" => "{} run(s) supprimé(s) ; worktree : {}",
        "The run's worktree no longer exists" => "Le worktree du run n'existe plus",
        "Only Claude Code sessions can be resumed" => "Seules les sessions Claude Code peuvent être reprises",
        "interactive" => "interactif",
        "headless" => "headless",
        "Drop to attach" => "Déposer pour joindre",
        "Attach…" => "Joindre…",
        "Insert file paths, or drop files on the terminal" => "Insère des chemins de fichiers, ou déposez des fichiers sur le terminal",
        "End of run" => "Fin de run",
        "commit" => "commit",
        "push" => "push",
        "open a pull request" => "ouvrir une pull request",
        "keep worktree" => "garder le worktree",
        "remove worktree" => "supprimer le worktree",
        "remove if clean" => "supprimer s'il est propre",
        "{} (set by x-run in factory.yaml)" => "{} (défini par x-run dans factory.yaml)",
        "Commit leftovers" => "Commiter les changements restants",
        "Push the branch" => "Pousser la branche",
        "Open a pull request" => "Ouvrir une pull request",
        "Worktree" => "Worktree",
        "Merge requests and pipelines" => "Merge requests et pipelines",
        "Repository host unavailable" => "Hébergeur du dépôt indisponible",
        "Open merge requests" => "Merge requests ouvertes",
        "No open merge request." => "Aucune merge request ouverte.",
        "Scheduler" => "Planificateur",
        "Recurring headless runs, from x-schedules in factory.yaml or made here" => "Runs headless récurrents, définis dans x-schedules de factory.yaml ou créés ici",
        "New schedule" => "Nouvelle planification",
        "They run while Factoria is open, even minimized to the menu bar. A run missed while it was closed starts once on the next launch." => "Elles s'exécutent tant que Factoria est ouvert, même réduit dans la barre des menus. Un run manqué pendant la fermeture démarre une fois au lancement suivant.",
        "No schedule" => "Aucune planification",
        "Add one here, or under x-schedules in factory.yaml." => "Ajoutez-en une ici, ou sous x-schedules dans factory.yaml.",
        "local" => "locale",
        "paused" => "en pause",
        "next {}" => "prochain {}",
        "deleted" => "supprimé",
        "last run {} ({})" => "dernier run {} ({})",
        "never run" => "jamais lancé",
        "Save to factory.yaml" => "Enregistrer dans factory.yaml",
        "Pause" => "Mettre en pause",
        "Run now" => "Lancer maintenant",
        "Edit schedule" => "Modifier la planification",
        "Update the dependencies and open a pull request" => "Mets à jour les dépendances et ouvre une pull request",
        "main one" => "principal",
        "Enabled" => "Activée",
        "Give the schedule a name" => "Donnez un nom à la planification",
        "This project already has a schedule with that name" => "Ce projet a déjà une planification de ce nom",
        "Describe the task to run" => "Décrivez la tâche à lancer",
        "First run {}" => "Premier run {}",
        "Scheduled run started" => "Run planifié démarré",
        "Schedule '{}' saved" => "Planification '{}' enregistrée",
        "Failed to save schedule: {}" => "Échec de l'enregistrement de la planification : {}",
        "Schedule '{}' moved to factory.yaml" => "Planification '{}' déplacée dans factory.yaml",
        "Failed to update factory.yaml: {}" => "Échec de la mise à jour de factory.yaml : {}",
        "No run yet" => "Aucun run pour l'instant",
        "The runs of this project show up here." => "Les runs de ce projet apparaissent ici.",
        "Versioning" => "Versionning",
        "Project actions" => "Actions du projet",
        "Archive project…" => "Archiver le projet…",
        "Archive project" => "Archiver le projet",
        "Archive « {} »?" => "Archiver « {} » ?",
        "The project disappears from the list, the dashboard and the scheduler. Its files, run history and scores are kept: importing it brings it back." => "Le projet disparaît de la liste, du tableau de bord et du planificateur. Ses fichiers, son historique de runs et ses scores sont conservés : un import le fait revenir.",
        "To confirm, type the project name: {}" => "Pour confirmer, tapez le nom du projet : {}",
        "Name matches." => "Le nom correspond.",
        "Target git repositories" => "Dépôt(s) git cible(s)",
        "Single repo" => "Dépôt unique",
        "Scan folder (multi-repo)" => "Scanner un dossier (multi-dépôts)",
        "Scan" => "Scanner",
        "Select a parent folder containing one or more git repositories." => "Choisissez un dossier parent contenant un ou plusieurs dépôts git.",
        "Create project ({} repo(s))" => "Créer le projet ({} dépôt(s))",
        "Created project '{}' with {} repository(ies)" => "Projet '{}' créé avec {} dépôt(s)",
        "Destination:" => "Destination :",
        "Existing project ({})" => "Projet existant ({})",
        "Create new project" => "Créer un nouveau projet",
        "{} selected · creates a new project with factory.yaml & targets.local.yaml" => "{} sélectionné(s) · crée un nouveau projet (factory.yaml & targets.local.yaml)",
        "A project already exists in {} (import it or choose another name)" => "Un projet existe déjà dans {} (importez-le ou choisissez un autre nom)",
        "Cannot archive previous folder: {}" => "Impossible de déplacer l'ancien dossier archivé : {}",
        _ => s,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_passes_through_and_french_translates() {
        assert_eq!(translate("Dashboard", false), "Dashboard");
        assert_eq!(translate("Dashboard", true), "Tableau de bord");
        assert_eq!(translate("lamy", true), "lamy");
    }

    #[test]
    fn trf_fills_placeholders_in_order() {
        assert_eq!(
            trf("Gate {} marked '{}'", &[&"ab12", &"approved"]),
            "Gate ab12 marked 'approved'"
        );
        assert_eq!(trf("no placeholder", &[&1]), "no placeholder");
    }
}
