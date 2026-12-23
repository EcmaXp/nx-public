def capable($caps; $name): $caps | any(.[]; . == $name);

if type != "array" or length == 0 then error("Ollama listed no models") else . end
| map(
    (.show.capabilities // []) as $caps
    | select(capable($caps; "completion") and capable($caps; "tools"))
    | {
        id: (.name | sub(":latest$"; "")),
        contextWindow: ([(.show.model_info // {}) | to_entries[] | select(.key | endswith("context_length")) | .value][0]),
        input: (if capable($caps; "vision") then ["text", "image"] else ["text"] end),
        reasoning: capable($caps; "thinking")
      }
    | with_entries(select(.value != null))
  )
| if length == 0 then error("no Ollama model supports tool calls") else . end
