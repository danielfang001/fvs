import Counter.Events

namespace Counter

/-- A run starts with `created` and has no other `created`. -/
def wf : List Event → Bool
  | .ext (.created _) :: rest => rest.all fun | .ext (.created _) => false | _ => true
  | _ => false

def WF (evs : List Event) : Prop := wf evs = true

instance : DecidablePred WF := fun evs => inferInstanceAs (Decidable (wf evs = true))

end Counter
