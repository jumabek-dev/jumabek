# Writing a skill

A skill is a separate OS process. JumaBek writes one line of JSON to its stdin and reads one line back from its stdout. That is the whole contract, so a skill can be written in any language, installed by dropping a binary in `~/.jumabek/skills`, and killed on its own if it hangs.

You can write one yourself, or let JumaBek write it (see [How it works](../README.md#how-it-works)). Either way the rules below apply.

## The protocol

The types are in `jumabek_sdk/src/protocol.rs`. A request has an `id`, a `method` and optional `params` (a string):

```jsonc
// request, one line on stdin
{"id":1,"method":"execute","params":"{\"method\":\"execute_command\",\"args\":\"ls\"}"}

// response, one line on stdout
{"id":1,"payload":{"Output":{"Text":"file1.txt\nfile2.txt"}}}
```

The request `method` is one of:

| Method | Answer (`payload`) |
|---|---|
| `execute` | `Output` (a `SkillOutput`) or `Error` (a `SkillError`). `params` is a JSON string holding `method`, `args` and, optionally, `caller`. |
| `get_metadata` | `Metadata`: `name`, `version`, `description` and, optionally, `settings`. |
| `available_methods` | `Methods`: a list of `method`, `description`, `args_description` and `read_only`. |
| `health_check` | `Health`: `true` or `false`. |

`SkillOutput` is `{"Text": "..."}`, `{"Json": ...}`, `{"Binary": [...]}` or `"Empty"`. `SkillError` is one of `NotFound`, `ExecutionFailed`, `InvalidArgs`, `Recoverable` or `Fatal`, each carrying a message, for example `{"Error":{"NotFound":"unknown method 'x'"}}`.

Stdout belongs to the protocol. Anything else you print must go to stderr. The Python and Node helpers enforce this for you.

## Read-only methods

Each method can declare `read_only`. Set it to `true` only when calling the method changes nothing outside the skill's own process: it only looks. The default is `false`, and a skill written before the flag existed is treated as one that may change things.

The flag is enforced by the core, not by the model:

- In `plan` and `watch` modes only read-only methods may run.
- The `orchestrator` and `reader` roles may call only read-only methods.
- A `thinker` calls none, and a `doer` or `builder` calls any.

When unsure, leave it out. See [Safety](safety.md).

Give a skill that has side-effecting methods separate read-only ones for the same data, so `plan`, `watch` and the `reader` role can still use it. The bundled `shell_executor` does this: `execute_command` is not read-only, while `read_file`, `list_dir`, `stat`, `grep` and `pwd` are, and are enforced in code (no shell, no process, no writes), not only declared. `telegram` adds `peek`, which shows collected messages without clearing them the way `drain` does. Enforce the flag in the skill itself: a method that is declared read-only but can be talked into writing is a bug.

## In Rust

Link `jumabek_sdk` and implement `SkillModule`:

```rust
use jumabek_sdk::{MethodInfo, ModuleMetadata, SkillError, SkillModule, SkillOutput};

struct WordCount { metadata: ModuleMetadata }

#[async_trait::async_trait]
impl SkillModule for WordCount {
    fn get_metadata(&self) -> &ModuleMetadata { &self.metadata }
    fn health_check(&self) -> bool { true }

    fn available_methods(&self) -> Vec<MethodInfo> {
        vec![MethodInfo {
            method: "count".to_string(),
            description: "Count the words in a piece of text".to_string(),
            args_description: "The text to count".to_string(),
            read_only: true,
        }]
    }

    async fn execute(&self, method: &str, args: &str) -> Result<SkillOutput, SkillError> {
        match method {
            "count" => Ok(SkillOutput::Text(args.split_whitespace().count().to_string())),
            other => Err(SkillError::NotFound(format!("unknown method '{}'", other))),
        }
    }
}

#[tokio::main]
async fn main() {
    let metadata = ModuleMetadata {
        name: "word_count".to_string(),
        version: "0.1.0".to_string(),
        description: "Counts the words in a piece of text".to_string(),
        settings: Vec::new(), // see "Settings and keys" below
    };
    jumabek_sdk::runtime::run_skill(WordCount { metadata }).await.unwrap();
}
```

Build it, put the binary in `~/.jumabek/skills`, and it is there on the next start.

## In Python or Node

When JumaBek writes a skill in Python or Node, it places a small `jumabek` helper next to the code so the wire format is never written by hand. The helper points `print` and `console.log` at stderr, so a stray debug line cannot corrupt the response.

```python
import jumabek

def execute(method, args):
    if method == "count":
        return str(len(args.split()))
    raise jumabek.SkillError("unknown method: " + method, kind="NotFound")

jumabek.run(name="word_count", version="0.1.0",
            description="Counts the words in a piece of text",
            methods=[{"method": "count",
                      "description": "Count the words in a piece of text",
                      "args_description": "The text to count",
                      "read_only": True}],
            execute=execute)
```

```js
const jumabek = require("./jumabek");

jumabek.run({
  name: "word_count",
  version: "0.1.0",
  description: "Counts the words in a piece of text",
  methods: [{ method: "count",
              description: "Count the words in a piece of text",
              args_description: "The text to count",
              read_only: true }],
  async execute(method, args) {
    if (method === "count") return String(args.split(/\s+/).filter(Boolean).length);
    throw new jumabek.SkillError("unknown method: " + method, "NotFound");
  },
});
```

`args` is always a string. If a method takes structured input, agree on JSON and parse it yourself. A method that is asked for a name it does not have must answer `NotFound`.

## Install layout

A Rust skill installs as one binary. A Python or Node skill installs as `~/.jumabek/skills/<name>.d/` (code, helper and dependencies) beside a launcher named `<name>` (`<name>.cmd` on Windows). The skill layer only ever sees an executable path.

## Settings and keys

A skill runs with a stripped environment. It cannot see the agent's own credentials and must never contain a hard-coded key. A skill's settings reach that skill, and only that skill, as `JUMABEK_SKILL_*` variables.

Declare what the skill needs in its metadata (`settings`: a key, whether it is a secret, whether it is required, and a description). The user never edits a file for it. When a required setting is missing, the core answers the call with a setup request instead of running the skill. A secret is then asked for hidden (`RequestSecret`, or `/secret set skills.<name>.<key>`) and written to `secrets.toml` without the model seeing it. An ordinary setting is changed with `SetSetting` or `/set skills.<name>.<key> <value>` and stored in `config.toml`. The skill restarts with the new value.

For example, `skills.weather.city` and `skills.weather.api_key` arrive as `JUMABEK_SKILL_CITY` and `JUMABEK_SKILL_API_KEY`. Keys are uppercased and anything not a letter or digit becomes `_`. A key a skill declares secret can never be set through `SetSetting`, however it is spelled. In `auto` the agent applies a skill's ordinary settings itself and tells you; in the other modes it asks first.

## How a generated skill is checked

When JumaBek writes a skill it builds it in a container (the Rust, Python and Node images can be set under `[preflight]`), runs it with no network and a read-only filesystem, and calls every declared method plus one it never declared. A skill must answer the undeclared name the way it answers any unknown method, or the build fails. The `GenerateChunk` action carries a `language` of `rust`, `python` or `node`.
