# cotangent-tower-exotica

Adversarial weakening of derived deformation theory over cyclic, non-Noetherian, non-reduced $\mathbb{F}_p$-algebras.

## Commands

```bash
PYTHONPATH=cotangent-tower-exotica/src python3 cotangent-tower-exotica/instrument/cli.py --input-json '{"prime":3,"generators":2,"relations":[[0,1],[1,0]],"nilpotency":2}'
python3 cotangent-tower-exotica/certs/T-01/verify.py
pytest -q cotangent-tower-exotica/tests
