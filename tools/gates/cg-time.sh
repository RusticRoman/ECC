fastest() {
  dir=$1 log=$2
  shift 2
  secs=""
  for _ in 1 2 3; do
    start=$(perl -MTime::HiRes=time -e 'printf "%.3f", time')
    (cd "$dir" && "$@" >"$log" 2>&1)
    code=$?
    end=$(perl -MTime::HiRes=time -e 'printf "%.3f", time')
    run=$(echo "$end - $start" | bc)
    if [ "$code" -ne 0 ]; then
      secs=$run
      return
    fi
    if [ -z "$secs" ] || [ "$(echo "$run < $secs" | bc)" -eq 1 ]; then
      secs=$run
    fi
  done
}
