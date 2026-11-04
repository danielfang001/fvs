import Fvs.Bounded

/-!
# What the engine reads from a graph's Lean files

A model file declares its `ModelMeta`; a spec file declares its drafts; an
examples file declares runs on the model that a draft must accept or reject.
The engine reads these through the REPL, so the Lean files stay the source of
truth.
-/

namespace Fvs

inductive Level where
  | external | internal
  deriving DecidableEq, Repr

/-- What a model describes and relies on. -/
structure ModelMeta where
  /-- Source files the model describes. -/
  files : List String
  /-- Repo tag or commit. -/
  commit : String
  /-- For each step constructor: (file, first line, last line) ranges it covers. -/
  steps : List (String × List (String × Nat × Nat))
  /-- Ids from assumptions.yaml the model relies on. -/
  assumptions : List String
  deriving Repr

/-- A candidate spec, tagged with the ticket requirement or hazard it covers. -/
structure Draft (E : Type) where
  name : String
  level : Level
  /-- e.g. `["R2"]`, or `["hazard:loss"]`. -/
  covers : List String
  /-- One plain-English sentence. -/
  doc : String
  spec : Spec E
  /-- The locked spec from an earlier PR that this draft replaces, if any.
  Replacing one is a declared change request: the gate classifies it as a
  strengthening or a weakening, and a person signs off. -/
  replaces : Option String := none

/-- What kind of change a PR is, judged from its ticket and diff. A refactor
or optimization must keep every caller-visible promise. -/
inductive PrKind where
  | refactor | optimization | feature

def PrKind.name : PrKind → String
  | .refactor => "refactor" | .optimization => "optimization" | .feature => "feature"

/-- A declared request to remove a locked spec, with the ticket requirement
that justifies it. -/
structure Removal where
  spec : String
  requirement : String
  reason : String

/-- What an example runs: steps of the model, or a hand-written event list
(with whether that run is complete). Bad examples are usually event lists,
since a correct model can't produce the run the spec must reject. -/
inductive Run {X I : Type} (M : Model X I) where
  | model (config : M.Config) (steps : List M.Step)
  | trace (events : List (Ev X I)) (complete : Bool)

/-- A run the named draft must accept (`good`) or reject. -/
structure Example {X I : Type} (M : Model X I) where
  spec : String
  run : Run M
  good : Bool
  note : String

def Example.check {X I} (M : Model X I) (drafts : List (Draft (Ev X I))) (ex : Example M) : Bool × String :=
  let tag := s!"{ex.spec} [{ex.note}]"
  let outcome := match ex.run with
    | .model c steps => M.outcome c steps
    | .trace evs done => some (evs, done)
  match drafts.find? (·.name == ex.spec), outcome with
  | none, _ => (false, s!"FAIL {tag}: no draft named {ex.spec}")
  | _, none => (false, s!"FAIL {tag}: some step of the model run is not enabled")
  | some d, some (evs, done) =>
      let holds := decide (d.spec.holds evs done)
      let want := if ex.good then "holds" else "violated"
      let got := if holds then "holds" else "violated"
      if holds == ex.good then (true, s!"ok {tag}")
      else (false, s!"FAIL {tag}: expected {want}, got {got}")

/-- Example results, plus a line for each draft that lacks a good or a bad example. -/
def checkExamples {X I} (M : Model X I) (drafts : List (Draft (Ev X I))) (exs : List (Example M)) : List String :=
  let lines := exs.map fun ex => (Example.check M drafts ex).2
  let missing := drafts.flatMap fun d =>
    let mine := exs.filter (·.spec == d.name)
    let isModelRun (ex : Example M) := match ex.run with | .model .. => true | .trace .. => false
    (if mine.any (fun ex => ex.good && isModelRun ex) then [] else [s!"FAIL {d.name}: no good example that is a run of the model"]) ++
    (if mine.any (!·.good) then [] else [s!"FAIL {d.name}: no bad example"])
  lines ++ missing

/-! ## Model mutants

A mutant is the model with one plausible bug: the same states and steps, but a
different `step` (and, rarely, `obs`). The gate checks that some spec, new or
locked, rejects each mutant on a bounded run. A mutant no spec rejects is a
bug the PR's specs would let through. -/

structure Mutant {X I : Type} (M : Model X I) where
  name : String
  /-- The bug, in one sentence. -/
  note : String
  step : M.Config → M.State → M.Step → Option M.State
  obs : M.Config → M.State → M.Step → List (Ev X I) := M.obs
  /-- Write `inferInstanceAs (DecidableEq Graph.V<k>.Step)`. -/
  deq : DecidableEq M.Step

/-- The mutant as a model. It only offers the original model's candidate
steps, so `complete` holds by construction. -/
def Mutant.model {X I} {M : Model X I} (m : Mutant M) : Model X I :=
  have := m.deq
  { M with
    step := fun c s st => if st ∈ M.candidates c s then m.step c s st else none
    obs := m.obs
    complete := by
      intro c s st s' h
      by_cases hm : st ∈ M.candidates c s
      · exact hm
      · simp [hm] at h }

/-! ## JSON for the engine (used only by engine-generated check files) -/

def jsonStr (s : String) : String :=
  "\"" ++ s.foldl (fun acc c => acc ++ match c with
    | '"' => "\\\"" | '\\' => "\\\\" | '\n' => "\\n" | '\t' => "\\t" | c => c.toString) "" ++ "\""

def jsonList (xs : List String) : String := "[" ++ ", ".intercalate xs ++ "]"

def ModelMeta.json (m : ModelMeta) : String :=
  let steps := m.steps.map fun (st, rs) =>
    jsonList [jsonStr st, jsonList (rs.map fun (f, a, b) => jsonList [jsonStr f, toString a, toString b])]
  "{\"files\": " ++ jsonList (m.files.map jsonStr) ++ ", \"commit\": " ++ jsonStr m.commit ++
  ", \"steps\": " ++ jsonList steps ++ ", \"assumptions\": " ++ jsonList (m.assumptions.map jsonStr) ++ "}"

def Draft.json {E} (d : Draft E) : String :=
  "{\"name\": " ++ jsonStr d.name ++ ", \"level\": " ++ jsonStr (match d.level with | .external => "external" | .internal => "internal") ++
  ", \"covers\": " ++ jsonList (d.covers.map jsonStr) ++ ", \"doc\": " ++ jsonStr d.doc ++
  ", \"replaces\": " ++ (match d.replaces with | some n => jsonStr n | none => "null") ++ "}"

def Removal.json (r : Removal) : String :=
  "{\"spec\": " ++ jsonStr r.spec ++ ", \"requirement\": " ++ jsonStr r.requirement ++ ", \"reason\": " ++ jsonStr r.reason ++ "}"

def Mutant.json {X I} {M : Model X I} (m : Mutant M) : String :=
  "{\"name\": " ++ jsonStr m.name ++ ", \"note\": " ++ jsonStr m.note ++ "}"

end Fvs
