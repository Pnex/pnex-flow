app-name = PNeX Flow
nav-flows = Flows
nav-nodes = Nodes
nav-editor = Flow editor
nav-collapse = Collapse the menu
nav-expand = Expand the menu
theme-auto = Theme: auto
theme-light = Theme: light
theme-dark = Theme: dark

flows-title = Flows
flows-subtitle = The flows deployed on this runtime.
flows-rev = Revision
flows-state = Runtime state
flows-state-start = Started
flows-state-stop = Stopped
flows-col-name = Name
flows-col-kind = Kind
flows-col-nodes = Nodes
flows-col-status = Status
flows-kind-tab = Flow
flows-kind-subflow = Subflow
flows-disabled = Disabled
flows-enabled = Enabled
flows-open = Open in the editor
flows-empty = No flow is deployed. Open the flow editor to create one.
flows-config-nodes = { $count ->
    [one] { $count } configuration node
   *[other] { $count } configuration nodes
}

nodes-title = Nodes
nodes-subtitle = The node types compiled into this runtime.
nodes-col-type = Type
nodes-col-module = Module
nodes-col-version = Version
nodes-col-state = State
nodes-filter = Filter by type or module
nodes-empty = No node type matches the filter.
nodes-count = { $count ->
    [one] { $count } node type
   *[other] { $count } node types
}

state-loading = Loading
state-error = The runtime did not answer: { $detail }
action-retry = Try again
action-refresh = Refresh

not-found-title = Page not found
not-found-back = Back to the flows
