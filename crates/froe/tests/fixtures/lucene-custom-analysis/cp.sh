A=/a
CP=$A/org/apache/jackrabbit/oak-lucene/1.90.0/oak-lucene-1.90.0.jar
for j in oak-api oak-core oak-core-spi oak-store-spi oak-commons oak-shaded-guava oak-query-spi oak-jackrabbit-api oak-security-spi; do CP=$CP:$A/org/apache/jackrabbit/$j/1.90.0/$j-1.90.0.jar; done
CP=$CP:$A/org/apache/jackrabbit/jackrabbit-jcr-commons/2.22.3/jackrabbit-jcr-commons-2.22.3.jar:$A/org/apache/sling/org.apache.sling.jcr.jcr-wrapper/2.0.0/org.apache.sling.jcr.jcr-wrapper-2.0.0.jar:$A/org/apache/sling/org.apache.sling.commons.log/6.0.4/org.apache.sling.commons.log-6.0.4-all.jar:$A/commons-io/commons-io/2.21.0/commons-io-2.21.0.jar:$A/commons-codec/commons-codec/1.21.0/commons-codec-1.21.0.jar:$A/org/apache/commons/commons-collections4/4.5.0/commons-collections4-4.5.0.jar
export CP
