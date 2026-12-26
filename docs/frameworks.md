# Supported frameworks

Spul runs on a project as its framework's own starter lays it out. To show it,
one small shop is written in each web framework below, and one end-to-end
suite runs unchanged on all of them ([examples/shop](../examples/shop/README.md)).
Express, NestJS and Flask are tested by a small API written in each
([the samples](../probe/conformance/samples/README.md)).

The tables are what CI tested, where and how often: on "each change" to Spul,
or "each night". An earlier version that is still supported has a row of its
own where it is tested too. A framework or a version that is not here may well
work, but nothing shows that it does.

<!-- From what CI ran, by examples/shop/scripts/frameworks.ts: do not edit. -->

| Framework | Version | With | Its own tests | Linux, Chrome | Linux, Firefox | Windows, Chrome | Windows, Firefox |
| --- | --- | --- | --- | --- | --- | --- | --- |

| Framework | Version | With | Its own tests | Linux | Windows |
| --- | --- | --- | --- | --- | --- |

<!-- The end of what CI ran. -->

A CI job that passes records what it tested and the versions that were
installed, and a last job compares the records with the tables. When they
differ that job fails and prints the tables that belong here.
