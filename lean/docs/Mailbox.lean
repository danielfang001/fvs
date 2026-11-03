import Fvs

/-!
# Worked example: a one-slot mailbox (not toolq)

Shows the file shapes the engine expects: a model with its meta, configs and
marked observation function; drafts; examples; a proof. The system is
made up:

```python
class Mailbox:                      # mailbox.py
    def __init__(self):             # 2
        self._lock = threading.Lock()
        self._item = None
    def put(self, x):               # 5
        with self._lock:            # 6
            if self._item is not None:
                raise Full()
            self._item = x          # 9
    def take(self):                 # 10
        with self._lock:            # 11
            x, self._item = self._item, None
            return x                # 13
```
-/

namespace Mailbox
open Fvs

inductive Ext where
  | putCalled (x : Nat) | putOk (x : Nat) | putFull (x : Nat) | took (x : Option Nat)
  deriving DecidableEq, Repr

inductive Impl where
  deriving DecidableEq, Repr

abbrev Event := Ev Ext Impl

/-! ## Model -/

structure Config where
  puts : Nat          -- the caller puts 1..puts
  deriving Repr

structure State where
  next : Nat
  item : Option Nat
  deriving Repr

inductive Step where
  | put | take
  deriving DecidableEq, Repr

def step (c : Config) (s : State) : Step → Option State
  | .put => if s.next > c.puts then none
            else some { s with next := s.next + 1, item := if s.item.isNone then some s.next else s.item }
  | .take => some { s with item := none }

-- @obs begin
def obs (_ : Config) (s : State) : Step → List Event
  | .put => [.ext (.putCalled s.next), .ext (if s.item.isNone then .putOk s.next else .putFull s.next)]
  | .take => [.ext (.took s.item)]
-- @obs end

def model : Model Ext Impl where
  Config := Config
  State := State
  Step := Step
  valid _ := true
  init _ := { next := 1, item := none }
  initObs _ := []
  step := step
  candidates _ _ := [.put, .take]
  complete _ _ st _ _ := by cases st <;> simp
  obs := obs

def modelMeta : ModelMeta where
  files := ["mailbox.py"]
  commit := "v1"
  steps := [("put", [("mailbox.py", 6, 9)]), ("take", [("mailbox.py", 11, 13)])]
  assumptions := ["Lock.atomic"]

/-- Small configs for bounded checks. -/
def configs : List Config := [{ puts := 3 }]

/-! ## Specs, drafts, examples -/

def isTookSome : Ext → Bool | .took (some _) => true | _ => false
def isPutOk : Ext → Bool | .putOk _ => true | _ => false

/-- Every item taken was put first: takes of an item never outnumber successful puts. -/
def takesBounded : Spec Ext where
  holds evs _ := evs.countP isTookSome ≤ evs.countP isPutOk
  dec _ _ := inferInstance

def drafts : List (Draft Event) := [
  { name := "takesBounded", level := .external, covers := ["R1"],
    doc := "Takes of an item never outnumber successful puts.", spec := takesBounded.ofExt }
]

def examples : List (Example model) := [
  { spec := "takesBounded", run := .model { puts := 1 } [.put, .take, .take], good := true,
    note := "put, take it, take again finds nothing" },
  { spec := "takesBounded", run := .trace [.ext (.took (some 1))] false, good := false,
    note := "an item taken that was never put" }
]

#guard (checkExamples model drafts examples).all (·.startsWith "ok")

/-! ## Proof -/

theorem takesBounded_holds : model.Satisfies takesBounded.ofExt := by
  apply Model.satisfies_of_inv (P := fun _ (s : State) evs =>
    (extEvents evs).countP isTookSome + (if s.item.isSome then 1 else 0) = (extEvents evs).countP isPutOk)
  · intro c _; rfl
  · intro c s evs st s' _ hP hs
    simp only [extEvents, List.filterMap_append, List.countP_append] at hP ⊢
    cases st <;> simp only [model, step] at hs <;> simp only [model, obs]
    all_goals (repeat' split at hs) <;> (try contradiction) <;> (try (injection hs with hs; subst hs))
    all_goals (cases h : s.item) <;> simp_all [isTookSome, isPutOk] <;> omega
  · intro c s evs _ hP
    simp only [Spec.ofExt, takesBounded]
    omega

end Mailbox

