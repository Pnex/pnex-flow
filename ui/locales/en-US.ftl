app-name = PNeX Flow
nav-flows = Flows
nav-nodes = Nodes
nav-editor = Node-RED editor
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
editor-empty = This flow is empty. Click +, then click a node type or drag it to its place.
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
editor-typed = { $label }: type
editor-tools = Tools
editor-tools-empty = There is no ai tool node.
editor-type-str = Text
editor-type-num = Number
editor-type-choice = Choice
editor-type-jsonata = Expression
editor-type-env = Env. variable
editor-type-json-bad = This is not a valid JSON text.
editor-type-num-bad = This is not a number.
editor-connector-account = Account
editor-connector-account-of = { $name } account
editor-connector-operation = Operation
editor-connector-trigger = Trigger
editor-connector-limit = Limit
editor-connector-limit-empty = Empty: the whole list
editor-connector-interval = Interval (s)
editor-connector-login = Login
editor-connector-token = Token
editor-connector-client-id = Client id
editor-connector-client-secret = Client secret
editor-connector-address = Webhook address
editor-connector-address-help = The service sends its events to this address.
editor-connector-address-failed = The webhook address did not load: { $detail }
editor-connector-redirect = Redirect URL
editor-connector-redirect-help = Copy this address into the settings of the service.
editor-connector-log-in = Log in
editor-connector-logged-in = Logged in
editor-connector-logged-out = Not logged in
editor-connector-deploy-first = Apply and deploy the client id and the client secret first.
editor-connector-login-failed = The login did not start: { $detail }
editor-connector-popup = permit the pop-up window of this page.

nav-executions = Executions
executions-title = Executions
executions-subtitle = What each start message did in the flows.
executions-off = This runtime does not record the executions.
executions-off-help = Add these lines to the configuration file pnex-flow.toml, then start the runtime again. The start messages are then on the disk of the runtime.
executions-filter-flow = Filter by flow
executions-filter-status = Filter by status
executions-all-flows = All flows
executions-all-statuses = All statuses
executions-count = { $count ->
    [one] { $count } execution
   *[other] { $count } executions
}
executions-last = The last { $count } executions
executions-dropped = { $count ->
    [one] { $count } execution is not in this list: the runtime was too busy, or the disk refused it.
   *[other] { $count } executions are not in this list: the runtime was too busy, or the disk refused them.
}
executions-empty = No execution yet. Start a flow, then refresh this page.
executions-no-match = No execution matches the filters.
executions-col-start = Start
executions-col-flow = Flow
executions-col-node = Start node
executions-col-time = Time
executions-col-name = Node
executions-col-count = Messages
executions-col-after = After
executions-running = Running
executions-success = Success
executions-error = Error
executions-stopped = Interrupted
executions-back = Executions
executions-gone = This execution is not in the history any more.
executions-nodes = Nodes
executions-msg = Start message
executions-no-msg = The start message is not in the history.
executions-caught = A catch node received this error.
executions-rerun-of = New run of another execution
executions-run = Run again
executions-run-title = Run this execution again?
executions-run-text = The recorded message goes out of the node "{ $node }" again, in the flow as it is deployed now.
executions-run-effects = All the effects happen again: requests, messages, writes to a database.
executions-cancel = Cancel
executions-no-node = The start node is not deployed any more, or it is disabled.
executions-flows-stopped = The flows are stopped. Start them first.
executions-not-recorded = The runtime does not record this flow now, or too many executions are running.
executions-blocked-running = This execution is not finished.
executions-blocked-size = It cannot run again: the start message is too large for the history.
executions-blocked-type = It cannot run again: the start message has a value that the history cannot keep, such as a date.
executions-blocked-request = It cannot run again: it started with an HTTP request, which is over.
executions-blocked-redacted = It cannot run again: the history hides a part of the start message.
executions-blocked-credential = It cannot run again: the start message had a credential, which the history does not keep.
