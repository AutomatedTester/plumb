# Sample components

One product card in each framework Spul has a harness for, laid out as the
framework's own starter lays out a project. The tests of `spul-build` and
`spul-engine` copy one to a repository of its own, give it a `package.json`,
and link the packages in from this repository's `node_modules`.

Only Angular's is a package here. Its compiler takes an older TypeScript than
the rest of this repository, and npm keeps that one in the sample. The others
are not packages, so that Spul does not build them as projects.
