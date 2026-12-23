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
flows-start = Start the flows
flows-stop = Stop the flows
flows-state-failed = The runtime did not change its state: { $detail }
flows-col-name = Name
flows-col-kind = Kind
flows-col-nodes = Nodes
flows-col-status = Status
flows-kind-tab = Flow
flows-kind-subflow = Subflow
flows-disabled = Disabled
flows-enabled = Enabled
flows-open = Open in the editor
flows-empty = No flow is deployed. Create the first one with the button New flow.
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

flows-edit = Edit
editor-back = Back
editor-not-found = This flow is not on the runtime.
editor-locked = This flow is locked. Unlock it in the Node-RED editor.
editor-dirty = Changes not deployed
editor-deploy = Deploy
editor-deployed = Deployed
editor-deploy-failed = The runtime refused the deploy: { $detail }
editor-conflict = Someone else deployed since you opened this flow. Reload to get their version: your changes are lost.
editor-reload = Reload
editor-leave = Your changes are not deployed.
editor-discard = Discard the changes
editor-stay = Keep editing
editor-unsaved = Apply or discard the changes of this form first.
editor-fit = Fit to view
editor-add = Add a node
editor-search = Search a node type
editor-defs-failed = The node types did not load, so you cannot add a node: { $detail }
editor-empty = This flow is empty. Click + to add a node.
editor-properties = Properties (JSON)
editor-properties-help = The credentials are in the form.
editor-properties-bad = Not valid: { $detail }
editor-apply = Apply
editor-delete = Delete the node
editor-close = Close
editor-debug = Debug
editor-debug-clear = Clear
editor-debug-empty = No message. A debug node shows here what it receives.
editor-offline = Connection to the runtime lost. Trying again.
editor-inject = Start this node
editor-inject-deploy = Deploy this node to start it
editor-inject-failed = The node did not start: { $detail }
editor-form = Form
editor-json = JSON
editor-form-bad = The JSON is not valid. Correct it in the JSON tab to get the form again.
editor-config-none = None
editor-config-missing = { $id } (not found)
editor-config = Configuration
editor-config-empty = No configuration node.
editor-config-edit = Edit this configuration node
editor-config-add = Create a configuration node
editor-config-users = { $count ->
    [0] not used
    [one] { $count } use
   *[other] { $count } uses
}
editor-config-used = { $count ->
    [one] A node uses it: remove this reference first.
   *[other] { $count } nodes use it: remove these references first.
}
editor-flow = Open flow
editor-flow-subflow = { $name } (subflow)
editor-port-input = Input
editor-port-output = Output { $number }
editor-port-add-output = Output
editor-port-status = Status
editor-port-remove = Delete the port
editor-flow-edit = Properties of the flow
editor-flow-delete = Delete the flow
editor-new-flow = New flow
editor-new-subflow = New subflow
editor-last-flow = The last flow cannot be deleted.
editor-credentials = Credentials
editor-credentials-help = The runtime encrypts them and never sends a password back. An empty field deletes the value.
editor-credentials-failed = The credentials did not load: { $detail }
editor-undo = Undo (Ctrl+Z)
editor-redo = Redo (Ctrl+Shift+Z)
login-title = Log in
login-username = Username
login-password = Password
login-submit = Log in
login-refused = Wrong username or password.
login-too-many = Too many attempts. Wait 10 minutes.
login-editor = This runtime has no login form. Log in to the Node-RED editor.
logout = Log out
editor-group-add = Group
editor-group-leave = Leave the group
editor-ungroup = Ungroup
editor-row-add = Add
editor-row-remove = Remove the row
editor-row-name = Name
editor-row-type = Type
editor-row-value = Value
editor-row-up = Move the row up
editor-global-env = Global variables
