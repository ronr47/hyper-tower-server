# Obstruction Oracle CLI

Run on foreign cyclic input:

```bash
PYTHONPATH=cotangent-tower-exotica/src:cotangent-tower-exotica python3 cotangent-tower-exotica/instrument/cli.py \
  --input-json '{"prime":5,"generators":4,"relations":[[0,2],[2,0],[1,3],[3,1]],"nilpotency":2}'
