# Spec style

Spec documents and step tests follow these rules.

## Links

- Only the index links. Every other document names what it relies on, such
  as Step 2 or the manifest grammar, and the index says where each name lives.
- A heading keeps its text, so links to it hold.

## Evergreen

- Say only what stays true: no status (pending, implemented), history (was,
  now, replaced), version stamps, or plans. Open work and the decisions
  behind the text live in `portal.vine`; git keeps the history.

## Once

- Each requirement, definition, and construction has one home; elsewhere,
  name it.
- Security that no single step establishes lives in the trust contract. A
  byte format that more than one document uses lives in the encoding. Which
  steps use a setting lives in the settings table; a step names a setting
  where it uses it.

## Steps

- `# Step N: Verb phrase`, then an opening in plain words. It first gives the
  step's role in the whole: what the step gives portals, and where it sits
  among the steps. Then it says who acts, what goes in, what comes out, and
  the one idea to hold. The opening adds no requirements.
- Requirements follow as bullets. When a step builds or governs more than one
  thing, a `##` heading groups the bullets for each, and a construction's
  formula leads its section.
- `## Hands on` closes the step: each output and the step that takes it.
- A diagram may illustrate a step; it adds no requirements.
- BCP 14 key words mark requirements. Formulas are rendered math in the
  encoding's notation.

## Step tests

- Each step has one module, `sNN_` plus the step file's name, whose doc
  comment is the step's title.
- A module checks what its step states, through `portal-cli` or the `portal`
  library, with expected values taken or computed from the spec, never copied
  from the implementation. Behavior no step states is tested beside the tool
  that has it.
- A module checks that its step carries no links.
