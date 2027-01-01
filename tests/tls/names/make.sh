#!/bin/sh
# Makes the certificates of tests/tls_names.rs, valid for 100 years: authorities that may
# only sign for some names, and who they signed for. `expected.txt` is what OpenSSL says of
# each one. Run it again only to add a case (needs OpenSSL 3).
set -eu
cd "$(dirname "$0")"
rm -f ./*.pem ./*.key expected.txt
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
n=1

key() { openssl ecparam -name prime256v1 -genkey -noout -out "$1"; }

# signed NAME SUBJECT EXTENSIONS ISSUER
signed() {
  n=$((n + 1))
  printf '%b' "$3" > "$tmp/ext"
  openssl req -new -key "$tmp/$1.key" -subj "$2" -utf8 -out "$tmp/csr" 2> /dev/null
  openssl x509 -req -in "$tmp/csr" -CA "$tmp/$4.pem" -CAkey "$tmp/$4.key" -set_serial $n -days 36500 -extfile "$tmp/ext" -out "$tmp/$1.pem" 2> /dev/null
}

CA='basicConstraints=critical,CA:TRUE\nkeyUsage=critical,keyCertSign\n'

# root NAME [EXTENSIONS]
root() {
  key "$tmp/$1.key"
  printf '[req]\ndistinguished_name=dn\n[dn]\n[v3]\n%b%b' "$CA" "${2:-}" > "$tmp/conf"
  openssl req -x509 -new -key "$tmp/$1.key" -subj "/CN=BinX $1" -days 36500 -config "$tmp/conf" -extensions v3 -out "$tmp/$1.pem"
}

# authority NAME ISSUER LIMITS
authority() {
  key "$tmp/$1.key"
  signed "$1" "/CN=Authority $1" "$CA$3" "$2"
}

key leaf.key

# leaf NAME HOST SUBJECT SAN ROOT AUTHORITY...: NAME.pem has the chain, without its root.
leaf() {
  name=$1 host=$2 subject=$3 san=$4 top=$5
  shift 5
  cp leaf.key "$tmp/$name.key"
  signed "$name" "$subject" "basicConstraints=CA:FALSE\n${san:+subjectAltName=$san\n}" "$1"
  : > "$tmp/chain"
  for a in "$@"; do [ "$a" = "$top" ] || cat "$tmp/$a.pem" >> "$tmp/chain"; done
  cat "$tmp/$name.pem" "$tmp/chain" > "$name.pem"
  case $host in *.*.*.*[0-9]) as=-verify_ip ;; *) as=-verify_hostname ;; esac
  said=refused
  more=
  [ -s "$tmp/chain" ] && more="-untrusted $tmp/chain"
  # shellcheck disable=SC2086
  openssl verify -CAfile "$tmp/$top.pem" $more $as "$host" "$tmp/$name.pem" > "$tmp/said" 2>&1 && said=accepted
  echo "$name $host $top $said" >> expected.txt
}

root root
root small 'nameConstraints=permitted;DNS:good.test\n'
authority good root 'nameConstraints=permitted;DNS:good.test\n'
authority marked root 'nameConstraints=critical,permitted;DNS:good.test\n'
authority nobank root 'nameConstraints=excluded;DNS:bank.test\n'
authority local root 'nameConstraints=permitted;IP:127.0.0.0/255.0.0.0\n'
authority nolocal root 'nameConstraints=excluded;IP:127.0.0.0/255.0.0.0\n'
authority laval root 'nameConstraints=permitted;dirName:who\n[who]\nO=Laval Bakery\n'
authority mail root 'nameConstraints=permitted;email:good.test\n'
authority under good ''
authority free root ''

leaf good-under shop.good.test '/CN=a' DNS:shop.good.test root good
leaf good-itself good.test '/CN=a' DNS:good.test root good
leaf good-capitals shop.good.test '/CN=a' DNS:Shop.GOOD.test root good
leaf good-other bank.test '/CN=a' DNS:bank.test root good
leaf good-ends-alike notgood.test '/CN=a' DNS:notgood.test root good
leaf good-and-other shop.good.test '/CN=a' DNS:shop.good.test,DNS:bank.test root good
leaf good-star a.good.test '/CN=a' 'DNS:*.good.test' root good
leaf good-common-name shop.good.test '/CN=shop.good.test' '' root good
leaf good-common-name-other bank.test '/CN=bank.test' '' root good
leaf marked-under shop.good.test '/CN=a' DNS:shop.good.test root marked
leaf marked-other bank.test '/CN=a' DNS:bank.test root marked
leaf nobank-good shop.good.test '/CN=a' DNS:shop.good.test root nobank
leaf nobank-bank bank.test '/CN=a' DNS:bank.test root nobank
leaf nobank-under www.bank.test '/CN=a' DNS:www.bank.test root nobank
leaf nobank-common-name www.bank.test '/CN=www.bank.test' '' root nobank
leaf local-in 127.0.0.1 '/CN=a' IP:127.0.0.1 root local
leaf local-out 10.0.0.1 '/CN=a' IP:10.0.0.1 root local
leaf local-dns shop.good.test '/CN=a' DNS:shop.good.test root local
leaf nolocal-in 127.0.0.1 '/CN=a' IP:127.0.0.1 root nolocal
leaf laval-in shop.good.test '/O=Laval Bakery/CN=a' DNS:shop.good.test root laval
leaf laval-capitals shop.good.test '/O=LAVAL bakery/CN=a' DNS:shop.good.test root laval
leaf laval-out shop.good.test '/O=Levis Bakery/CN=a' DNS:shop.good.test root laval
leaf mail-none shop.good.test '/CN=a' DNS:shop.good.test root mail
leaf mail-in shop.good.test '/CN=a' DNS:shop.good.test,email:zoe@good.test root mail
leaf mail-out shop.good.test '/CN=a' DNS:shop.good.test,email:zoe@bank.test root mail
leaf mail-subject shop.good.test '/CN=a/emailAddress=zoe@bank.test' DNS:shop.good.test root mail
leaf under-in shop.good.test '/CN=a' DNS:shop.good.test root under good
leaf under-out bank.test '/CN=a' DNS:bank.test root under good
leaf small-in shop.good.test '/CN=a' DNS:shop.good.test small small
leaf small-out bank.test '/CN=a' DNS:bank.test small small
leaf free-any bank.test '/CN=a' DNS:bank.test root free
cp "$tmp/root.pem" root.pem
cp "$tmp/small.pem" small.pem
cat expected.txt
