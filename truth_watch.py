import os
from pathlib import Path
from google import genai

key_file = Path.home() / ".gemini.key"
api_key = (
    os.environ.get("GOOGLE_API_KEY")
    or os.environ.get("GEMINI_API_KEY")
    or (key_file.read_text().strip() if key_file.exists() else "")
)

if not api_key or api_key.startswith("PASTE_") or "YOUR_ACTUAL" in api_key:
    raise SystemExit("[!] Missing valid API key. Save your AIza... key to ~/.gemini.key (chmod 600).")

client = genai.Client(api_key=api_key, vertexai=False)
response = client.models.generate_content(
    model="gemini-2.5-flash",
    contents="Reply with OK and a 5-word status check.",
)
print(response.text.strip())
