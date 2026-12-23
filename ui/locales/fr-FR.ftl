app-name = PNeX Flow
nav-flows = Flows
nav-nodes = Nœuds
nav-editor = Éditeur Node-RED
nav-collapse = Réduire le menu
nav-expand = Déplier le menu
theme-auto = Thème : automatique
theme-light = Thème : clair
theme-dark = Thème : sombre

flows-title = Flows
flows-subtitle = Les flows déployés sur ce runtime.
flows-rev = Révision
flows-state = État du runtime
flows-state-start = Démarré
flows-state-stop = Arrêté
flows-start = Démarrer les flows
flows-stop = Arrêter les flows
flows-state-failed = Le runtime n'a pas changé d'état : { $detail }
flows-col-name = Nom
flows-col-kind = Sorte
flows-col-nodes = Nœuds
flows-col-status = Statut
flows-kind-tab = Flow
flows-kind-subflow = Sous-flow
flows-disabled = Désactivé
flows-enabled = Activé
flows-empty = Aucun flow n'est déployé. Créez le premier avec le bouton Nouveau flow.
flows-config-nodes = { $count ->
    [one] { $count } nœud de configuration
   *[other] { $count } nœuds de configuration
}

nodes-title = Nœuds
nodes-subtitle = Les types de nœud compilés dans ce runtime.
nodes-col-type = Type
nodes-col-module = Module
nodes-col-version = Version
nodes-col-state = État
nodes-filter = Filtrer par type ou module
nodes-empty = Aucun type de nœud ne correspond au filtre.
nodes-count = { $count ->
    [one] { $count } type de nœud
   *[other] { $count } types de nœud
}

state-loading = Chargement
state-error = Le runtime n'a pas répondu : { $detail }
action-retry = Réessayer
action-refresh = Actualiser

not-found-title = Page introuvable
not-found-back = Retour aux flows

flows-edit = Modifier
editor-back = Retour
editor-not-found = Ce flow n'est pas sur le runtime.
editor-locked = Ce flow est verrouillé. Déverrouillez-le dans l'éditeur Node-RED.
editor-dirty = Modifications non déployées
editor-deploy = Déployer
editor-deployed = Déployé
editor-deploy-failed = Le runtime a refusé le déploiement : { $detail }
editor-conflict = Quelqu'un d'autre a déployé depuis l'ouverture de ce flow. Rechargez pour obtenir sa version : vos modifications sont perdues.
editor-reload = Recharger
editor-leave = Vos modifications ne sont pas déployées.
editor-discard = Abandonner les modifications
editor-stay = Continuer l'édition
editor-unsaved = Appliquez ou abandonnez d'abord les modifications de ce formulaire.
editor-fit = Ajuster à la vue
editor-add = Ajouter un nœud
editor-search = Chercher un type de nœud
editor-defs-failed = Les types de nœud n'ont pas chargé, l'ajout est impossible : { $detail }
editor-empty = Ce flow est vide. Cliquez sur +, puis cliquez sur un type de nœud ou glissez-le à sa place.
editor-properties = Propriétés (JSON)
editor-properties-help = Les identifiants et les mots de passe sont dans le formulaire.
editor-properties-bad = Non valide : { $detail }
editor-apply = Appliquer
editor-delete = Supprimer le nœud
editor-close = Fermer
editor-debug = Débogage
editor-debug-clear = Effacer
editor-debug-empty = Aucun message. Un nœud debug affiche ici ce qu'il reçoit.
editor-offline = Connexion au runtime perdue. Nouvel essai en cours.
editor-inject = Démarrer ce nœud
editor-inject-deploy = Déployez ce nœud pour le démarrer
editor-inject-failed = Le nœud n'a pas démarré : { $detail }
editor-form = Formulaire
editor-json = JSON
editor-form-bad = Le JSON n'est pas valide. Corrigez-le dans l'onglet JSON pour retrouver le formulaire.
editor-config-none = Aucun
editor-config-missing = { $id } (introuvable)
editor-config = Configuration
editor-config-empty = Aucun nœud de configuration.
editor-config-edit = Modifier ce nœud de configuration
editor-config-add = Créer un nœud de configuration
editor-config-users = { $count ->
    [0] inutilisé
    [one] { $count } utilisation
   *[other] { $count } utilisations
}
editor-config-used = { $count ->
    [one] Un nœud l'utilise : retirez d'abord cette référence.
   *[other] { $count } nœuds l'utilisent : retirez d'abord ces références.
}
editor-flow = Flow ouvert
editor-flow-subflow = { $name } (sous-flow)
editor-port-input = Entrée
editor-port-output = Sortie { $number }
editor-port-add-output = Sortie
editor-port-status = Statut
editor-port-remove = Supprimer le port
editor-flow-edit = Propriétés du flow
editor-flow-delete = Supprimer le flow
editor-new-flow = Nouveau flow
editor-new-subflow = Nouveau sous-flow
editor-last-flow = Le dernier flow ne se supprime pas.
editor-credentials = Identifiants
editor-credentials-help = Le runtime les chiffre et ne renvoie jamais un mot de passe. Un champ vide efface la valeur.
editor-credentials-failed = Les identifiants ne se chargent pas : { $detail }
editor-undo = Annuler (Ctrl+Z)
editor-redo = Rétablir (Ctrl+Maj+Z)
login-title = Connexion
login-username = Utilisateur
login-password = Mot de passe
login-submit = Se connecter
login-refused = Utilisateur ou mot de passe incorrect.
login-too-many = Trop de tentatives. Attendez 10 minutes.
login-editor = Ce runtime n'a pas de connexion par formulaire. Connectez-vous dans l'éditeur Node-RED.
logout = Se déconnecter
editor-group-add = Grouper
editor-group-leave = Sortir du groupe
editor-ungroup = Dissocier le groupe
editor-row-add = Ajouter
editor-row-remove = Supprimer la ligne
editor-row-name = Nom
editor-row-type = Type
editor-row-value = Valeur
editor-row-up = Monter la ligne
editor-global-env = Variables globales
editor-typed = { $label } : type
editor-tools = Outils
editor-tools-empty = Aucun nœud ai tool.
editor-type-str = Texte
editor-type-num = Nombre
editor-type-choice = Choix
editor-type-jsonata = Expression
editor-type-env = Variable d'env.
editor-type-json-bad = Ce texte JSON n'est pas valide.
editor-type-num-bad = Ce n'est pas un nombre.
editor-connector-account = Compte
editor-connector-account-of = Compte { $name }
editor-connector-operation = Opération
editor-connector-trigger = Déclencheur
editor-connector-limit = Limite
editor-connector-limit-empty = Vide : toute la liste
editor-connector-interval = Intervalle (s)
editor-connector-login = Connexion
editor-connector-token = Jeton
editor-connector-client-id = Identifiant client
editor-connector-client-secret = Secret client
editor-connector-address = Adresse du webhook
editor-connector-address-help = Le service envoie ses événements à cette adresse.
editor-connector-address-failed = L'adresse du webhook ne se charge pas : { $detail }
editor-connector-redirect = URL de redirection
editor-connector-redirect-help = Copiez cette adresse dans les réglages du service.
editor-connector-log-in = Se connecter
editor-connector-logged-in = Connecté
editor-connector-logged-out = Non connecté
editor-connector-deploy-first = Appliquez puis déployez d'abord l'identifiant et le secret client.
editor-connector-login-failed = La connexion n'a pas démarré : { $detail }
editor-connector-popup = autorisez la fenêtre pop-up de cette page.

nav-executions = Exécutions
executions-title = Exécutions
executions-subtitle = Ce que chaque message de départ a fait dans les flows.
executions-off = Ce runtime n'enregistre pas les exécutions.
executions-off-help = Ajoutez ces lignes au fichier de configuration pnex-flow.toml, puis redémarrez le runtime. Les messages de départ sont alors sur le disque du runtime.
executions-filter-flow = Filtrer par flow
executions-filter-status = Filtrer par statut
executions-all-flows = Tous les flows
executions-all-statuses = Tous les statuts
executions-count = { $count ->
    [one] { $count } exécution
   *[other] { $count } exécutions
}
executions-last = Les { $count } dernières exécutions
executions-dropped = { $count ->
    [one] { $count } exécution manque dans cette liste : le runtime était trop chargé, ou le disque l'a refusée.
   *[other] { $count } exécutions manquent dans cette liste : le runtime était trop chargé, ou le disque les a refusées.
}
executions-empty = Aucune exécution pour l'instant. Lancez un flow, puis actualisez cette page.
executions-no-match = Aucune exécution ne correspond aux filtres.
executions-col-start = Début
executions-col-flow = Flow
executions-col-node = Nœud de départ
executions-col-time = Durée
executions-col-name = Nœud
executions-col-count = Messages
executions-col-after = Après
executions-running = En cours
executions-success = Succès
executions-error = Erreur
executions-stopped = Interrompue
executions-back = Exécutions
executions-gone = Cette exécution n'est plus dans l'historique.
executions-nodes = Nœuds
executions-msg = Message de départ
executions-no-msg = Le message de départ n'est pas dans l'historique.
executions-caught = Un nœud catch a reçu cette erreur.
executions-rerun-of = Relance d'une autre exécution
executions-run = Relancer
executions-run-title = Relancer cette exécution ?
executions-run-text = Le message enregistré repart du nœud « { $node } », dans le flow tel qu'il est déployé maintenant.
executions-run-effects = Tous les effets se produisent à nouveau : requêtes, messages, écritures en base de données.
executions-cancel = Annuler
executions-no-node = Le nœud de départ n'est plus déployé, ou il est désactivé.
executions-flows-stopped = Les flows sont arrêtés. Démarrez-les d'abord.
executions-not-recorded = Le runtime n'enregistre pas ce flow actuellement, ou trop d'exécutions sont en cours.
executions-blocked-running = Cette exécution n'est pas terminée.
executions-blocked-size = Relance impossible : le message de départ est trop grand pour l'historique.
executions-blocked-type = Relance impossible : le message de départ a une valeur que l'historique ne peut pas garder, comme une date.
executions-blocked-request = Relance impossible : l'exécution a commencé par une requête HTTP, qui est terminée.
executions-blocked-redacted = Relance impossible : l'historique masque une partie du message de départ.
executions-blocked-credential = Relance impossible : le message de départ contenait un identifiant secret, que l'historique ne garde pas.
