#!/bin/zsh
# Builds this benchmark in every language and times it: see ../compute.sh.
# ROUNDS=7 ./run.sh for more rounds (5 by default).
exec "${0:A:h}/../compute.sh" sieve/sieve sieve/sieve_tuned
