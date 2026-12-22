app-name = PNeX Flow
nav-flows = Flows
nav-nodes = Nœuds
nav-editor = Éditeur de flows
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
flows-col-name = Nom
flows-col-kind = Sorte
flows-col-nodes = Nœuds
flows-col-status = Statut
flows-kind-tab = Flow
flows-kind-subflow = Sous-flow
flows-disabled = Désactivé
flows-enabled = Activé
flows-open = Ouvrir dans l'éditeur
flows-empty = Aucun flow n'est déployé. Ouvrez l'éditeur de flows pour en créer un.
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
