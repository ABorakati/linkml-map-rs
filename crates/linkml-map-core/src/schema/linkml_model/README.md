# Vendored LinkML metamodel schemas

These are the YAML schemas `linkml_runtime` ships for the `linkml:` import prefix.
Upstream's `SchemaView` maps `linkml:<name>` to `<SCHEMA_DIRECTORY>/<name>.yaml` (the
default importmap `{"linkml:": SCHEMA_DIRECTORY}`, `utils/schemaview.py`
`_resolved_importmap`) and loads these files from the installed package rather than
the network, so the metamodel always matches the runtime. This port embeds the same
files (`include_str!` in `../imports.rs`) and loads them through the same imports
closure as any other import.

Do not edit them. To refresh, copy the files from the `linkml_runtime` the pinned
upstream lock installs and update the table below.

## Provenance

- Package: `linkml-runtime` **1.12.1** (the version `uv.lock` of linkml-map v0.6.0 pins),
  from PyPI.
- Path in the package: `linkml_runtime/linkml_model/model/schema/`.
- `linkml_model` upstream commit (`linkml_runtime/linkml_model/UPSTREAM_SHA`):
  `7ed5ce72378213973f49810a3d2ac6d7241d5554` (linkml/linkml-model).
- Licence: CC0 1.0 Universal (public-domain dedication). The package declares
  `License-Expression: CC0-1.0`, and each schema but `array.yaml` carries
  `license: https://creativecommons.org/publicdomain/zero/1.0/`.

| File | Bytes | sha256 |
|---|---:|---|
| `annotations.yaml` | 832 | `ac3ddb343ed896e1327bcc5edc3ad2b90d6d2a288e4c66a14780a9a024195523` |
| `array.yaml` | 5199 | `ee2293dc03eb4c4b2432af0e01f876b928f2c256a1a1de83a91b168623022f7a` |
| `datasets.yaml` | 7872 | `be0e41b44476f357aa2e389f9ffdf179dcf150a98c45b7dfb9c203cb0a8c5899` |
| `extensions.yaml` | 1164 | `c48fb79aa4ad851403b169eb2bcb942127ee783b5d64267f756b96c86150d7c8` |
| `mappings.yaml` | 2753 | `b1ce39b3bcb62f264f8ecd548be75d9f47a81738f6a8c4285c7f537d9a97d75f` |
| `meta.yaml` | 102070 | `581d8e739ceb049983d0db5d4008643a6ea6cc64f983228192fcb23db40d28e4` |
| `types.yaml` | 7296 | `1c79b264397bec0eadb404d22e9b163458f1b889809b3b482ecc39c98743fe00` |
| `units.yaml` | 2847 | `4a7d5184aa062b31196861c3df2f0047a194cd6a615dd263f06518392b521821` |
| `validation.yaml` | 2959 | `ce16bf42a6f7d10c3cddce3910348fa6cc9cf77f14f4b176839305d4be0ae57b` |

The sha256 values match the `RECORD` of the installed `linkml_runtime-1.12.1.dist-info`.
