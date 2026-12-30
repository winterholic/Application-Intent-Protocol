# G-06 Spring Boot + JPA/Hibernate actual normalized SaaS baseline
Review target root-integrated G06 on main8feeea23, unchanged cases.json and contract_runner.py (basis 3af20bff90e8e179f794501f7a6ae7682d868e06). Java expected.json derived from independent Python seed/expected_effect for each of the 19 cases, not from observed responses; source generator included.
- Maven3.10.3 official archive downloaded and SHA512 matched published Maven Central digest; JRE Java21.0.13.1. Neither Maven/Gradle nor javac originally available. Maven via environment's normal proxy after initial direct DNS failure. Approved isolated installs only; no user or project dependency changes.
- Initial javac build failure preserved (JRE without javac); Maven documented non-javac compiler configuration with plexus-compiler-eclipse2.15.0, ECJ3.36.0, target Java21. Initial extension retry failed due transient proxy rotation, succeeded with the current same authorized proxy. No policy bypass, no alternate registry.
- Spring Boot4.0.10 official dependency-managed stack, Tomcat11.0.27, Hibernate7.2.25.Final, H2 2.4.240, JPA EntityManager + JPQL, Spring transaction management and JDBC test oracle. Actual real loopback 127.0.0.1 HTTP port assigned by OS via RANDOM_PORT, no external service. JUnit one test method: 19/19 same normalized cases exact HTTP status, body, ordered full committed DB business rows + receipt count; final actor/key/result receipt lookup. Maven BUILD SUCCESS, 1/1 tests, 0 errors/failures/skips. Test starter emitted self-attach warning (unused Mockito, no mocks) and slower startup, but full test succeeded.
- Model implementation uses real entity mappings and H2 relational DDL with foreign keys/unique receipt, scoped JPA query/update with version increment, explicit role/tenant/projection policy and synthetic principal map. No Spring Data repository interfaces, QueryDSL, Spring Security or actual JWT. JPA does not automatically provide these custom rules. Separate JDBC oracle uses live H2 connection via JdbcTemplate outside transactional service call. No added fault-trigger test in Spring; 19 includes negative/no-effect and replay cases.
- Same case contract, H2 differs from PostgreSQL/SQLite; not identical engine, durable writes, concurrency, production authentication, perf/LOC, or complete AIP workload. G06 still IN_PROGRESS.
Official primary source confirmations (2026-12-25):
 https://maven.apache.org/docs/history.html
 https://maven.apache.org/plugins-archives/maven-compiler-plugin-3.12.1/non-javac-compilers.html
 https://spring.io/blog/2026/11/20/spring-boot-4-0-10-available-now/
 https://docs.spring.io/spring-boot/4.0/system-requirements.html
 https://docs.spring.io/spring-boot/4.0/reference/data/sql.html
 https://docs.spring.io/spring-boot/4.0/how-to/data-initialization.html
 https://docs.spring.io/spring-data/jpa/reference/jpa/transactions.html
 https://docs.spring.io/spring-boot/4.0/appendix/dependency-versions/index.html
Reproduce from archive with Java21 runtime and Maven3.10.3 (normal network configuration):
 cd spring
 python3 -B generate_expected.py
 mvn --batch-mode -Dmaven.repo.local="$PWD/.m2" test
Exact downloaded jar/pom checksums (including build/test dependencies) and Maven distribution SHA512 included; inventory is verification evidence, not a Maven enforcement lock. No cached dependencies, generated classes, or local proxy config shipped.

Raw actual source/test archive libfile_fd54a5371bf4819183651dfe7361e597 (61,985 B, SHA-256 bc8553b48484e69413f66f61c637ef8344e0a48fc59468f83c762b20496d5c9d).
Isolated reference fixture only; no default project dependency or WBS promotion.
