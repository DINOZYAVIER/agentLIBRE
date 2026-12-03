# The bench (AGL-165, D8): one benchmark run of a flow — the woken model
# writes it from the script's output; the raw output stays in a file and
# only its path and the exit code travel in the wake.
{
  statuses = [ "open" "passed" "failed" "dropped" ];
  initial = "open";
  edges = {
    open = [ "passed" "failed" "dropped" ];
  };
  fields = {
    command = {
      kind = "string";
      required = true;
      default = "";
      description = "The bench command, as the flow ran it.";
    };
    exit = {
      kind = "string";
      required = true;
      default = "";
      description = "Its exit code, as the wake brought it.";
    };
    deps = {
      kind = "refs";
      default = [ ];
      description = "The artifacts this one waits for.";
    };
    supersedes = {
      kind = "refs";
      default = [ ];
      description = "The runs of the same thing this one replaces.";
    };
  };
  body = [
    { heading = "Goal"; hint = "What was measured and what would count as a pass."; }
    { heading = "Raw"; hint = "Where the script's raw output stands, and the table drawn from it."; }
    { heading = "Verdict"; hint = "Passed or failed, in the model's own words, with the numbers that decide."; }
  ];
  actions = {
    edit = [ "open" ];
    append = [ "open" ];
    remove = [ "open" "dropped" ];
  };
  prefix = "bench";
}
